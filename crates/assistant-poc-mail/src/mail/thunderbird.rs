use futures_util::future::BoxFuture;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashSet;
use time::{Duration, OffsetDateTime, UtcOffset, format_description::well_known::Rfc3339};
use withnav_harness::{mcp::McpManager, settings::Settings, tools::Tool};

use super::{Baseline, Batch, History, Mail, MailError, MailSource};

const SERVER: &str = "thunderbird";

#[derive(Clone, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ThunderbirdConfig {
    /// One harness MCP declaration (stdio or Streamable HTTP), not a whole config.json.
    pub mcp: Value,
    pub account_id: String,
    pub folder_path: String,
    #[serde(default = "default_overlap_days")]
    pub overlap_days: u16,
}

fn default_overlap_days() -> u16 {
    3
}

impl std::fmt::Debug for ThunderbirdConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ThunderbirdConfig").finish_non_exhaustive()
    }
}

/// Discovery output for the operator: tool names, account IDs and folder paths, not account
/// identities, message headers, bodies, tool descriptions or schemas.
#[derive(Debug, Serialize)]
pub struct ThunderbirdProbe {
    pub discovered_tools: Vec<String>,
    pub accounts: Vec<ProbeAccount>,
    pub folders: Vec<ProbeFolder>,
    pub message_identity: &'static str,
    pub message_date: &'static str,
    pub scoped_folder_found: bool,
    pub body_read_advertised: bool,
    /// The first page matched the response contract; this does not prove complete enumeration.
    pub paginated_search_verified: bool,
    pub live_imap_sync_confirmed: bool,
    /// Thunderbird exposes neither a durable arrival cursor nor an enumeration snapshot.
    pub lossless_ingestion_supported: bool,
    pub coverage_warning: &'static str,
}

#[derive(Debug, Serialize)]
pub struct ProbeAccount {
    pub id: String,
}

#[derive(Debug, Serialize)]
pub struct ProbeFolder {
    pub account_id: String,
    pub path: String,
}

/// A message of [`ThunderbirdSource::recent_read_only`] with the exact id it was fetched by: the
/// Thunderbird-local id when the server exposes one, else its RFC Message-ID. Only meaningful
/// inside the source's own account and folder; [`ThunderbirdSource::message_read_only`] fetches
/// the same message again by it.
pub struct LocatedMail {
    pub mail: Mail,
    pub locator: String,
}

/// Owns a dedicated harness rmcp manager. Never install its tools in an agent registry.
pub struct ThunderbirdSource {
    mcp: std::sync::Arc<McpManager>,
    config: ThunderbirdConfig,
}

#[derive(Clone, Copy)]
enum ReadTool {
    Accounts,
    Folders,
    Search,
    Message,
    Refresh,
}

impl ReadTool {
    fn read_only(name: &str) -> Option<Self> {
        match name {
            "listAccounts" => Some(Self::Accounts),
            "listFolders" => Some(Self::Folders),
            "searchMessages" => Some(Self::Search),
            "getMessage" => Some(Self::Message),
            _ => None,
        }
    }
    fn name(self) -> &'static str {
        match self {
            Self::Accounts => "listAccounts",
            Self::Folders => "listFolders",
            Self::Search => "searchMessages",
            Self::Message => "getMessage",
            Self::Refresh => "refreshFolder",
        }
    }

    fn fields(self) -> &'static [&'static str] {
        match self {
            Self::Accounts => &[],
            Self::Folders => &["accountId", "folderPath"],
            Self::Refresh => &["folderPath"],
            Self::Search => &[
                "query",
                "folderPath",
                "startDate",
                "endDate",
                "maxResults",
                "offset",
                "sortOrder",
                "includeSubfolders",
                "searchBody",
                "dedupByMessageId",
                "countOnly",
            ],
            Self::Message => &[
                "messageId",
                "folderPath",
                "saveAttachments",
                "includeInlineImages",
                "bodyFormat",
                "rawSource",
            ],
        }
    }
}

impl ThunderbirdSource {
    /// Call inside a Tokio runtime. Invalid config is rejected before starting a transport.
    pub fn start(config: ThunderbirdConfig) -> Result<Self, MailError> {
        if !valid_id(&config.account_id)
            || !valid_id(&config.folder_path)
            || !(1..=90).contains(&config.overlap_days)
        {
            return Err(MailError::Configuration);
        }
        let mut settings = Settings::default();
        settings.set_dotted("mcp", json!({ (SERVER): config.mcp }));
        if !matches!(settings.mcp().as_slice(), [(_, Ok(declaration))] if declaration.enabled) {
            return Err(MailError::Configuration);
        }
        Ok(Self {
            mcp: McpManager::start(&settings),
            config,
        })
    }

    pub async fn shutdown(&self) {
        self.mcp.shutdown().await;
    }

    /// Read a bounded recent page without calling refresh or any mail mutation tool.
    /// Results are a best-effort snapshot of one folder, not a lossless arrival stream.
    pub async fn recent_read_only(
        &self,
        now: OffsetDateTime,
        days: u16,
        limit: usize,
    ) -> Result<Vec<LocatedMail>, MailError> {
        if !(1..=90).contains(&days) || !(1..=30).contains(&limit) {
            return Err(MailError::Configuration);
        }
        let inventory = self.inventory().await?;
        Self::check_tools(
            &inventory,
            &[
                ReadTool::Accounts,
                ReadTool::Folders,
                ReadTool::Search,
                ReadTool::Message,
            ],
        )?;
        self.check_scope().await?;
        let start = now
            .checked_sub(Duration::days(days.into()))
            .ok_or(MailError::Configuration)?;
        let from = start
            .format(&Rfc3339)
            .map_err(|_| MailError::Configuration)?;
        let through = now.format(&Rfc3339).map_err(|_| MailError::Configuration)?;
        let page: Page = self
            .call_read_only(
                "searchMessages",
                json!({
                    "query":"", "folderPath":self.config.folder_path, "startDate":from,
                    "endDate":through, "offset":0, "maxResults":limit, "sortOrder":"desc",
                    "includeSubfolders":false, "searchBody":false, "dedupByMessageId":false
                }),
            )
            .await?;
        if page.truncated
            || page.offset != 0
            || page.limit != limit
            || page.messages.len() != limit.min(page.total_matches)
            || page.has_more != (page.messages.len() < page.total_matches)
        {
            return Err(MailError::Incomplete);
        }
        let mut mails = Vec::with_capacity(page.messages.len());
        let mut seen = HashSet::new();
        for header in page.messages {
            let received_at =
                OffsetDateTime::parse(&header.date, &Rfc3339).map_err(|_| MailError::Incomplete)?;
            let identity = header.identity().ok_or(MailError::Incomplete)?;
            if header.folder_path != self.config.folder_path
                || received_at < start
                || received_at > now
                || !seen.insert(identity.clone())
            {
                return Err(MailError::Incomplete);
            }
            let locator = header
                .id
                .as_deref()
                .filter(|id| valid_id(id))
                .or_else(|| header.message_id.as_deref().filter(|id| valid_id(id)))
                .ok_or(MailError::Incomplete)?;
            let body = self.body(locator).await?;
            mails.push(LocatedMail {
                mail: Mail {
                    message_id: format!("{}{identity}", self.prefix()),
                    received_at,
                    sender: header.author,
                    subject: header.subject,
                    body,
                },
                locator: locator.to_owned(),
            });
        }
        Ok(mails)
    }

    /// Fetches the body of one message of the configured folder again, by the exact `locator`
    /// [`ThunderbirdSource::recent_read_only`] gave it. Read-only and targeted: it checks the
    /// account and folder like a read does, then calls `getMessage` once, never
    /// `searchMessages`, a refresh or any mail mutation. A message that is gone, answered under
    /// another id, encrypted or over 256 KiB is an error, never a guess.
    pub async fn message_read_only(&self, locator: &str) -> Result<String, MailError> {
        if !valid_id(locator) {
            return Err(MailError::Configuration);
        }
        let inventory = self.inventory().await?;
        Self::check_tools(
            &inventory,
            &[ReadTool::Accounts, ReadTool::Folders, ReadTool::Message],
        )?;
        self.check_scope().await?;
        self.body(locator).await
    }

    /// The configured account exists once, and the configured folder exists once, in it.
    async fn check_scope(&self) -> Result<(), MailError> {
        let accounts: Vec<Account> = self.call_read_only("listAccounts", json!({})).await?;
        if accounts
            .iter()
            .filter(|a| a.id == self.config.account_id)
            .count()
            != 1
        {
            return Err(MailError::Scope);
        }
        let folders: Vec<Folder> = self
            .call_read_only("listFolders", json!({"folderPath":self.config.folder_path}))
            .await?;
        if folders
            .iter()
            .filter(|f| f.path == self.config.folder_path)
            .count()
            != 1
            || !folders.iter().any(|f| {
                f.path == self.config.folder_path && f.account_id == self.config.account_id
            })
        {
            return Err(MailError::Scope);
        }
        Ok(())
    }

    /// The text body of the message of the configured folder named `locator`, checked to be that
    /// message: same id back, nothing withheld, at most 256 KiB.
    async fn body(&self, locator: &str) -> Result<String, MailError> {
        let detail: Message = self.call_read_only("getMessage", json!({
            "messageId":locator, "folderPath":self.config.folder_path, "saveAttachments":false,
            "includeInlineImages":false, "bodyFormat":"text", "rawSource":false
        })).await?;
        if detail.id != locator
            || detail.encrypted_content_withheld
            || detail.body.len() > 256 * 1024
        {
            return Err(MailError::Response("getMessage"));
        }
        Ok(detail.body)
    }

    async fn call_read_only<T: serde::de::DeserializeOwned>(
        &self,
        name: &str,
        args: Value,
    ) -> Result<T, MailError> {
        let tool = ReadTool::read_only(name).ok_or(MailError::Request("tool not allowed"))?;
        self.call(tool, args).await
    }

    async fn inventory(&self) -> Result<Vec<withnav_harness::mcp::McpTool>, MailError> {
        self.mcp.wait_until_settled().await;
        if !self
            .mcp
            .statuses()
            .iter()
            .any(|status| status.state == "ready")
        {
            return Err(MailError::Unavailable);
        }
        Ok(self.mcp.inventory())
    }

    fn check_tools(
        inventory: &[withnav_harness::mcp::McpTool],
        required: &[ReadTool],
    ) -> Result<(), MailError> {
        for &tool in required {
            let wire = format!("mcp__{SERVER}__{}", tool.name());
            let advertised = inventory
                .iter()
                .find(|t| t.name() == wire)
                .ok_or(MailError::Capability(tool.name()))?;
            let schema = advertised.schema();
            if !tool
                .fields()
                .iter()
                .all(|field| schema["parameters"]["properties"].get(field).is_some())
            {
                return Err(MailError::Capability(tool.name()));
            }
        }
        Ok(())
    }

    // The only dispatch path, with no arbitrary tool name or generic dispatch exposed.
    async fn call<T: serde::de::DeserializeOwned>(
        &self,
        tool: ReadTool,
        args: Value,
    ) -> Result<T, MailError> {
        let name = tool.name();
        let Value::Object(args) = args else {
            return Err(MailError::Request(name));
        };
        let raw = self
            .mcp
            .call_ui_tool(SERVER, name, args)
            .await
            .map_err(|_| MailError::Request(name))?;
        if raw["isError"] == true {
            return Err(MailError::Request(name));
        }
        let payload = if let Some(value) = raw.get("structuredContent").filter(|v| !v.is_null()) {
            value.clone()
        } else {
            let blocks = raw["content"].as_array().ok_or(MailError::Response(name))?;
            let [block] = blocks.as_slice() else {
                return Err(MailError::Response(name));
            };
            let text = block["text"]
                .as_str()
                .filter(|_| block["type"] == "text")
                .ok_or(MailError::Response(name))?;
            serde_json::from_str(text).map_err(|_| MailError::Response(name))?
        };
        if payload.get("error").is_some() {
            return Err(MailError::Request(name));
        }
        serde_json::from_value(payload).map_err(|_| MailError::Response(name))
    }

    /// Test the configured scope and page contract without calling the full-message tool.
    pub async fn probe(&self, now: OffsetDateTime) -> Result<ThunderbirdProbe, MailError> {
        let inventory = self.inventory().await?;
        Self::check_tools(&inventory, &[ReadTool::Accounts, ReadTool::Folders])?;
        let accounts: Vec<Account> = self.call(ReadTool::Accounts, json!({})).await?;
        let folders: Vec<Folder> = self.call(ReadTool::Folders, json!({})).await?;
        let account = accounts.iter().find(|a| a.id == self.config.account_id);
        let scoped_folder_found = account.is_some()
            && folders.iter().any(|f| {
                f.account_id == self.config.account_id && f.path == self.config.folder_path
            })
            && self.folder_count().await.is_ok();
        let imap = account.is_some_and(|a| a.kind == "imap");
        let paginated_search_verified =
            if scoped_folder_found && Self::check_tools(&inventory, &[ReadTool::Search]).is_ok() {
                let end = now.to_offset(UtcOffset::UTC);
                let start_time = end
                    .checked_sub(Duration::hours(24))
                    .ok_or(MailError::Configuration)?;
                let start = start_time
                    .format(&Rfc3339)
                    .map_err(|_| MailError::Configuration)?;
                let end = end.format(&Rfc3339).map_err(|_| MailError::Configuration)?;
                match self.page(&start, &end, 0, 1, imap).await {
                    Ok(page) => page.messages.iter().all(|header| {
                        header.folder_path == self.config.folder_path
                            && header.identity().is_some()
                            && OffsetDateTime::parse(&header.date, &Rfc3339)
                                .is_ok_and(|date| date >= start_time && date <= now)
                    }),
                    Err(_) => false,
                }
            } else {
                false
            };
        // The harness inventory exposes normalized wire names, never raw descriptions.
        let prefix = format!("mcp__{SERVER}__");
        let mut discovered_tools: Vec<_> = inventory
            .iter()
            .filter_map(|tool| tool.name().strip_prefix(&prefix).map(str::to_owned))
            .collect();
        discovered_tools.sort();
        Ok(ThunderbirdProbe {
            discovered_tools,
            accounts: accounts
                .into_iter()
                .filter(|a| valid_id(&a.id))
                .map(|a| ProbeAccount { id: a.id })
                .collect(),
            folders: folders
                .into_iter()
                .filter(|f| valid_id(&f.account_id) && valid_id(&f.path))
                .map(|f| ProbeFolder {
                    account_id: f.account_id,
                    path: f.path,
                })
                .collect(),
            message_identity: "RFC Message-ID within account and folder; not an IMAP UID",
            message_date: "RFC 3339 Thunderbird header date; not a durable arrival sequence",
            scoped_folder_found,
            body_read_advertised: Self::check_tools(&inventory, &[ReadTool::Message]).is_ok(),
            paginated_search_verified,
            live_imap_sync_confirmed: imap && paginated_search_verified,
            lossless_ingestion_supported: false,
            coverage_warning: "Bounded polling reconciles counts, not identities: offset races and backdated arrivals can escape detection when counts agree.",
        })
    }

    async fn page(
        &self,
        start: &str,
        end: &str,
        offset: usize,
        limit: usize,
        imap: bool,
    ) -> Result<Page, MailError> {
        let page: Page = self.call(ReadTool::Search, json!({
            "query": "", "folderPath": self.config.folder_path, "startDate": start, "endDate": end,
            "offset": offset, "maxResults": limit, "sortOrder": "asc", "includeSubfolders": false,
            "searchBody": false, "dedupByMessageId": false
        })).await?;
        if page.truncated
            || (imap
                && !page
                    .folder_refresh
                    .as_ref()
                    .is_some_and(|r| r.update_confirmed))
            || page.offset != offset
            || page.limit != limit
            || page.messages.len() != limit.min(page.total_matches.saturating_sub(offset))
            || offset > page.total_matches
            || page.has_more != (offset + page.messages.len() < page.total_matches)
        {
            return Err(MailError::Incomplete);
        }
        Ok(page)
    }

    fn prefix(&self) -> String {
        let ThunderbirdConfig {
            account_id,
            folder_path,
            ..
        } = &self.config;
        format!(
            "tb:{}:{account_id}:{}:{folder_path}:",
            account_id.len(),
            folder_path.len()
        )
    }

    async fn folder_count(&self) -> Result<usize, MailError> {
        let folders: Vec<Folder> = self
            .call(
                ReadTool::Folders,
                json!({"folderPath": self.config.folder_path}),
            )
            .await?;
        let mut exact = folders
            .iter()
            .filter(|folder| folder.path == self.config.folder_path);
        let folder = exact.next().ok_or(MailError::Scope)?;
        if exact.next().is_some() || folder.account_id != self.config.account_id {
            return Err(MailError::Scope);
        }
        folder.total_messages.ok_or(MailError::Count)
    }

    async fn refresh(&self) -> Result<usize, MailError> {
        let result: Refresh = self
            .call(
                ReadTool::Refresh,
                json!({"folderPath": self.config.folder_path}),
            )
            .await?;
        if !result.success
            || !result.update_confirmed
            || result.status.as_deref() != Some("loaded")
            || result.folder_path.as_deref() != Some(&self.config.folder_path)
        {
            return Err(MailError::Refresh);
        }
        result.total_after.ok_or(MailError::Count)
    }

    async fn count(
        &self,
        start: Option<&str>,
        end: Option<&str>,
        imap: bool,
    ) -> Result<usize, MailError> {
        let mut args = json!({"query": "", "folderPath": self.config.folder_path, "includeSubfolders": false,
            "searchBody": false, "dedupByMessageId": false, "countOnly": true});
        if let Some(start) = start {
            args["startDate"] = json!(start);
        }
        if let Some(end) = end {
            args["endDate"] = json!(end);
        }
        let result: Count = self.call(ReadTool::Search, args).await?;
        if result.truncated || (imap && !result.folder_refresh.is_some_and(|r| r.update_confirmed))
        {
            return Err(MailError::Incomplete);
        }
        Ok(result.count)
    }

    async fn older_count(&self, boundary: &str, imap: bool) -> Result<usize, MailError> {
        // Thunderbird uses inclusive bounds. Subtract the exact-boundary count rather
        // than subtracting a millisecond (which would leave a gap in microsecond dates).
        let inclusive = self.count(None, Some(boundary), imap).await?;
        let at_boundary = self.count(Some(boundary), Some(boundary), imap).await?;
        inclusive.checked_sub(at_boundary).ok_or(MailError::Count)
    }

    async fn poll(
        &self,
        cursor: Option<&str>,
        now: OffsetDateTime,
        history: &History,
    ) -> Result<Batch, MailError> {
        Self::check_tools(
            &self.inventory().await?,
            &[
                ReadTool::Accounts,
                ReadTool::Folders,
                ReadTool::Search,
                ReadTool::Message,
                ReadTool::Refresh,
            ],
        )?;
        let accounts: Vec<Account> = self.call(ReadTool::Accounts, json!({})).await?;
        let mut accounts = accounts.iter().filter(|a| a.id == self.config.account_id);
        let account = accounts.next().ok_or(MailError::Scope)?;
        if accounts.next().is_some() {
            return Err(MailError::Scope);
        }
        let imap = account.kind == "imap";
        let prefix = self.prefix();
        if cursor.is_some_and(|cursor| {
            !cursor
                .split_once('|')
                .is_some_and(|(_, id)| id.starts_with(&prefix))
        }) {
            return Err(MailError::Scope);
        }
        // A failed pass cannot move the lower boundary; catch up from the last committed scan.
        let now = now.to_offset(UtcOffset::UTC);
        let last = history.baseline.map_or(now, |baseline| baseline.checked_at);
        if last > now {
            return Err(MailError::Count);
        }
        let start = self
            .reconciliation_start(now, history)
            .ok_or(MailError::Count)?;
        let from = start.format(&Rfc3339).map_err(|_| MailError::Count)?;
        let through = now.format(&Rfc3339).map_err(|_| MailError::Count)?;
        self.folder_count().await?;
        let refreshed = self.refresh().await?;
        if self.folder_count().await? != refreshed
            || self.count(None, None, imap).await? != refreshed
        {
            return Err(MailError::Count);
        }
        let window_count = self.count(Some(&from), Some(&through), imap).await?;
        if window_count > 1000 {
            return Err(MailError::WindowLimit);
        }
        let older = self.older_count(&from, imap).await?;
        if let Some(previous) = history.baseline {
            let aged = history
                .admitted_dates
                .iter()
                .filter(|date| previous.start <= **date && **date < start)
                .count();
            let expected = previous
                .older_count
                .checked_add(aged)
                .ok_or(MailError::Count)?;
            if older > expected {
                return Err(MailError::Backdated);
            }
        }
        if older.checked_add(window_count) != Some(refreshed) {
            return Err(MailError::Count);
        }
        let mut seen = HashSet::new();
        let mut headers = Vec::new();
        let mut last_date = None;
        loop {
            let page = self.page(&from, &through, headers.len(), 50, imap).await?;
            if page.total_matches != window_count {
                return Err(MailError::Count);
            }
            for header in page.messages {
                let date = OffsetDateTime::parse(&header.date, &Rfc3339)
                    .map_err(|_| MailError::Incomplete)?;
                let identity = header.identity().ok_or(MailError::Incomplete)?;
                if header.folder_path != self.config.folder_path
                    || date < start
                    || date > now
                    || last_date.is_some_and(|last| last > date)
                    || !seen.insert(identity.clone())
                {
                    return Err(MailError::Incomplete);
                }
                last_date = Some(date);
                headers.push((header, date, identity));
            }
            if !page.has_more {
                break;
            }
        }
        let mut mails = Vec::with_capacity(headers.len());
        let mut bytes = 0;
        for (header, received_at, identity) in headers {
            let locator = header
                .id
                .as_deref()
                .filter(|id| valid_id(id))
                .or_else(|| header.message_id.as_deref().filter(|id| valid_id(id)))
                .ok_or(MailError::Incomplete)?;
            let detail: Message = self.call(ReadTool::Message, json!({"messageId": locator, "folderPath": self.config.folder_path,
                "saveAttachments": false, "includeInlineImages": false, "bodyFormat": "text", "rawSource": false})).await?;
            if detail.id != locator
                || detail.encrypted_content_withheld
                || detail.body.len() > 256 * 1024
            {
                return Err(MailError::Response("getMessage"));
            }
            bytes += detail.body.len();
            if bytes > 16 * 1024 * 1024 {
                return Err(MailError::Incomplete);
            }
            mails.push(Mail {
                message_id: format!("{prefix}{identity}"),
                received_at,
                sender: header.author,
                subject: header.subject,
                body: detail.body,
            });
        }
        if self.folder_count().await? != refreshed
            || self.count(None, None, imap).await? != refreshed
            || self.count(Some(&from), Some(&through), imap).await? != window_count
            || self.older_count(&from, imap).await? != older
        {
            return Err(MailError::Count);
        }
        Ok(Batch {
            mails,
            baseline: Some(Baseline {
                start,
                checked_at: now,
                older_count: older,
            }),
        })
    }

    /// Where this pass's window starts. The first pass, with a floor, starts at the floor, the
    /// whole backfill the owner asked for, however it compares with `overlap_days`. Later
    /// passes start `overlap_days` before the last committed check, but no later than the
    /// oldest message still awaiting screening, never before the previous window's start, and
    /// never before the floor.
    fn reconciliation_start(
        &self,
        now: OffsetDateTime,
        history: &History,
    ) -> Option<OffsetDateTime> {
        let millis = |at: OffsetDateTime| {
            let at = at.to_offset(UtcOffset::UTC);
            at.replace_nanosecond((at.nanosecond() / 1_000_000) * 1_000_000)
                .ok()
        };
        if history.baseline.is_none()
            && let Some(floor) = history.floor
        {
            return millis(floor);
        }
        let rolling = history
            .baseline
            .map_or(now, |baseline| baseline.checked_at)
            .to_offset(UtcOffset::UTC)
            .checked_sub(Duration::days(self.config.overlap_days.into()))?;
        let mut start = millis(rolling)?;
        if let Some(pending) = history.pending_since {
            start = start.min(millis(pending)?);
        }
        if let Some(baseline) = history.baseline {
            start = start.max(baseline.start);
        }
        if let Some(floor) = history.floor {
            start = start.max(millis(floor)?);
        }
        Some(start)
    }
}

impl MailSource for ThunderbirdSource {
    fn reconciliation_scope(&self) -> Option<String> {
        Some(self.prefix())
    }

    fn shutdown(&self) -> BoxFuture<'_, ()> {
        Box::pin(ThunderbirdSource::shutdown(self))
    }
    fn read<'a>(
        &'a self,
        cursor: Option<&'a str>,
        now: OffsetDateTime,
        history: &'a History,
    ) -> BoxFuture<'a, Result<Batch, MailError>> {
        Box::pin(async move {
            tokio::time::timeout(
                std::time::Duration::from_secs(120),
                self.poll(cursor, now, history),
            )
            .await
            .map_err(|_| MailError::Request("poll timeout"))?
        })
    }
}

fn valid_id(id: &str) -> bool {
    !id.trim().is_empty()
        && id.len() <= 2048
        && !id.contains('|')
        && !id.chars().any(char::is_control)
}

#[derive(Deserialize)]
struct Account {
    id: String,
    #[serde(rename = "type")]
    kind: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Folder {
    account_id: String,
    path: String,
    total_messages: Option<usize>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Page {
    messages: Vec<Header>,
    total_matches: usize,
    offset: usize,
    limit: usize,
    has_more: bool,
    #[serde(default)]
    truncated: bool,
    folder_refresh: Option<FolderRefresh>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FolderRefresh {
    #[serde(default)]
    update_confirmed: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Header {
    id: Option<String>,
    message_id: Option<String>,
    folder_path: String,
    date: String,
    #[serde(default)]
    author: String,
    #[serde(default)]
    subject: String,
}

impl Header {
    fn identity(&self) -> Option<String> {
        // The current extension exposes RFC Message-ID as `id`; variants exposing a
        // separate `messageId` use `id` as the Thunderbird-local fallback.
        let rfc = self
            .message_id
            .as_deref()
            .map(str::trim)
            .filter(|id| valid_id(id));
        let id = rfc.or(self.id.as_deref())?.trim();
        if !valid_id(id) {
            return None;
        }
        let id = id
            .strip_prefix('<')
            .and_then(|id| id.strip_suffix('>'))
            .unwrap_or(id);
        if !valid_id(id) {
            return None;
        }
        Some(format!(
            "{}:{id}",
            if rfc.is_some() || id.contains('@') {
                "rfc"
            } else {
                "tb"
            }
        ))
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Count {
    count: usize,
    #[serde(default)]
    truncated: bool,
    folder_refresh: Option<FolderRefresh>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Refresh {
    success: bool,
    #[serde(default)]
    update_confirmed: bool,
    status: Option<String>,
    folder_path: Option<String>,
    total_after: Option<usize>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Message {
    id: String,
    body: String,
    #[serde(default)]
    encrypted_content_withheld: bool,
}

#[cfg(test)]
mod read_only_tests {
    use super::ReadTool;

    #[test]
    fn rejects_mail_mutations_and_refresh() {
        for name in [
            "updateMessage",
            "deleteMessages",
            "sendMail",
            "refreshFolder",
            "markRead",
        ] {
            assert!(ReadTool::read_only(name).is_none());
        }
        for name in [
            "listAccounts",
            "listFolders",
            "searchMessages",
            "getMessage",
        ] {
            assert!(ReadTool::read_only(name).is_some());
        }
    }
}

import { Crew } from "./Crew";
import { CaretDown, CaretRight, MagnifyingGlass, Plugs, X } from "@phosphor-icons/react";
import { Fragment, useEffect, useRef, useState } from "react";
import type { AgentEntry, ModelEntry } from "../api/types";
import { windowSize } from "../lib/format";
import { groupCatalog, shortName, type CatalogRow } from "../lib/catalog";
import type { SessionChat } from "../session/useSessionChat";
import { useChatWords } from "../session/labels";
import { isStarShortcut, Star, useFavorites } from "../lib/favorites";
import type { ChatWords } from "../session/words";

// The model picker popover: a session override of the active agent's model and
// variant. Chat models only, grouped gateway › provider and collapsible, like
// the terminal picker (`crates/withnav-tui/src/catalog.rs`). It never writes config.json.

type Row = CatalogRow | { type: "favorites" };

/** The starred models first, under their own heading, then the catalogue as grouped. */
function buildRows(models: ModelEntry[], filter: string, collapsed: Set<string>, starred: (name: string) => boolean): Row[] {
  const catalog: Row[] = groupCatalog(models, filter, { collapsed: (key) => collapsed.has(key) });
  const first = groupCatalog(models.filter((m) => starred(m.name)), filter, { collapsed: () => false }).filter((row) => row.type === "model");
  return first.length ? [{ type: "favorites" }, ...first.map((row) => ({ ...row, direct: true })), ...catalog] : catalog;
}

export { shortName };

/** The highlighted model's full name, its variants and what it supports. */
function detail(m: ModelEntry, words: ChatWords["picker"]): string {
  const variants = m.variants?.length ? words.variants(m.variants.join(" ")) : words.noVariants;
  const caps = [m.supports_tools ? words.tools : "", m.supports_parallel_tool_calls ? words.parallel : ""].filter(Boolean).join(" · ");
  return [m.name, variants, caps].filter(Boolean).join(" · ");
}

export function ModelPicker({ chat, onClose, onSwitchAgent }: { chat: SessionChat; onClose: () => void; onSwitchAgent: (id: string) => void }) {
  const chatWords = useChatWords();
  const words = chatWords.picker;
  const agentBadge = (id: string) => {
    const name = chatWords.agentName(id);
    return name === null ? <Crew id={id} /> : <span className="crew">{name}</span>;
  };
  const agentText = (id: string) => chatWords.agentName(id) ?? id;
  const [filter, setFilter] = useState("");
  const [collapsed, setCollapsed] = useState<Set<string>>(() => new Set());
  const [tab, setTab] = useState(chat.agentId);
  const [cursor, setCursor] = useState(0);
  const listRef = useRef<HTMLDivElement>(null);
  const search = useRef<HTMLInputElement>(null);
  const dialog = useRef<HTMLDivElement>(null);
  const primaries = (chat.agents?.agents ?? []).filter((a) => a.mode === "primary" || a.mode === "all");
  const tabs = primaries.length ? primaries : [{ id: chat.agentId } as AgentEntry];
  const editing = tab === chat.agentId;
  const sel = chat.selection;
  const favorites = useFavorites("models");
  const starred = (name: string) => !!favorites?.has(name);
  const rows = buildRows(chat.chatModels, filter, collapsed, starred);
  /** The model just starred or unstarred: the highlight follows it where its row moved. */
  const moved = useRef<string | null>(null);
  const modelRows = rows.flatMap((row, i) => (row.type === "model" ? [i] : []));

  // What each primary agent runs now: the active one per the stream, the others per the server.
  const current = (a: AgentEntry): { model: string | null; variant: string | null; source?: string } =>
    a.id === chat.agentId ? { model: sel.model, variant: sel.variant } : { model: a.effective?.model ?? null, variant: a.effective?.variant ?? null, source: a.effective?.source };
  const usedBy = (name: string) => tabs.filter((a) => current(a).model === name).map((a) => <Fragment key={a.id}>{agentBadge(a.id)}</Fragment>);

  const shownAgent = tabs.find((a) => a.id === tab);
  const shown = shownAgent ? current(shownAgent) : { model: sel.model, variant: sel.variant };
  const assigned = chat.agents?.agents.find((a) => a.id === tab)?.assignment ?? null;
  const overridden = !!assigned && (assigned.model !== shown.model || (assigned.variant ?? null) !== (shown.variant ?? null));
  const shownModel = chat.chatModels.find((m) => m.name === shown.model);
  const variants = shownModel?.variants ?? [];

  useEffect(() => {
    // On a touch screen, focusing the search opens the keyboard over the list: only the owner's tap does.
    if (window.matchMedia?.("(pointer: coarse)").matches) dialog.current?.focus({ preventScroll: true });
    else search.current?.focus();
  }, []);
  useEffect(() => {
    // Start on the model in use; while searching, on the best match.
    const inUse = rows.findIndex((r) => r.type === "model" && r.model.name === shown.model);
    const first = rows.findIndex((r) => r.type === "model");
    setCursor(filter.trim() ? first : inUse >= 0 ? inUse : first);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [filter]);
  useEffect(() => {
    // Its row of the catalogue, which is there whether starred or not. The VS Code host answers later.
    if (!moved.current || !favorites) return;
    const at = rows.map((r) => (r.type === "model" ? r.model.name : null)).lastIndexOf(moved.current);
    moved.current = null;
    if (at >= 0) setCursor(at);
  }, [favorites && rows.filter((r) => r.type === "model").length]);
  useEffect(() => {
    listRef.current?.querySelector(`[data-row="${cursor}"]`)?.scrollIntoView({ block: "nearest" });
  }, [cursor]);

  const toggle = (key: string) =>
    setCollapsed((s) => {
      const next = new Set(s);
      if (next.has(key)) next.delete(key);
      else next.add(key);
      return next;
    });

  const choose = (model: ModelEntry) => {
    if (!editing) return;
    void chat.pickModel(model.name);
  };

  const onKey = (e: React.KeyboardEvent) => {
    if (e.key === "Escape") {
      e.preventDefault();
      if (filter) setFilter("");
      else onClose();
      return;
    }
    if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      e.preventDefault();
      if (!modelRows.length) return;
      const pos = modelRows.indexOf(cursor);
      const next = e.key === "ArrowDown" ? (pos + 1) % modelRows.length : (pos - 1 + modelRows.length) % modelRows.length;
      setCursor(modelRows[pos === -1 ? 0 : next]!);
      return;
    }
    if (e.key === "Enter") {
      e.preventDefault();
      const row = rows[cursor];
      if (row?.type === "model") choose(row.model);
      return;
    }
    if (isStarShortcut(e) && favorites) {
      e.preventDefault();
      const row = rows[cursor];
      if (row?.type === "model") {
        moved.current = row.model.name;
        favorites.toggle(row.model.name);
      }
      return;
    }
    if (e.altKey && e.code === "KeyA" && !e.getModifierState("AltGraph")) {
      // Folds every group, or unfolds them all once everything is folded.
      e.preventDefault();
      const anyOpen = rows.some((r) => (r.type === "gateway" || r.type === "provider") && !r.collapsed);
      if (!anyOpen) return setCollapsed(new Set());
      const all = new Set<string>();
      for (const m of chat.chatModels) {
        all.add(m.gateway);
        if (m.provider_group !== m.gateway) all.add(`${m.gateway}/${m.provider_group}`);
      }
      setCollapsed(all);
    }
  };

  const variantDesc = (() => {
    if (!shownModel) return "";
    const none = variants.length ? "" : `${words.noneForModel} `;
    // Without agents (the assistant's chat) there is no agent assignment to explain.
    if (!chat.agents) return none.trim();
    if (!editing) return `${none}${words.switchToEdit(tab)}`;
    if (!assigned) return `${none}${words.noOwnModel(tab)}`;
    if (overridden) return `${none}${words.overriddenDetail(tab, `${assigned.model}${assigned.variant ? ` · ${assigned.variant}` : ""}`)}`;
    return `${none}${words.sameAs(words.source(assigned.source), tab)}`;
  })();

  return (
    <div className="layer" onMouseDown={onClose}>
      <div className="picker" ref={dialog} tabIndex={-1} role="dialog" aria-label={words.title} onMouseDown={(e) => e.stopPropagation()} onKeyDown={onKey}>
        <div className="picker-tabs" role="tablist">
          {tabs.map((a) => {
            const c = current(a);
            return (
              <button key={a.id} type="button" role="tab" aria-selected={a.id === tab} className="picker-tab" onClick={() => setTab(a.id)}>
                <span className="t">
                  {agentBadge(a.id)}
                  {a.id === chat.agentId ? ` · ${words.active}` : ""}
                </span>
                <span className="s">
                  {c.model ? tabModelName(c.model, chat.chatModels) : words.unassigned}
                  {c.variant ? ` · ${c.variant}` : ""}
                </span>
              </button>
            );
          })}
        </div>
        <div className="search">
          <label>
            <MagnifyingGlass size={14} aria-hidden />
            <input
              ref={search}
              value={filter}
              onChange={(e) => setFilter(e.target.value)}
              placeholder={words.search}
              aria-label={words.search}
              role="combobox"
              aria-expanded="true"
              aria-controls="model-list"
              aria-activedescendant={rows[cursor]?.type === "model" ? `model-${cursor}` : undefined}
            />
          </label>
          <button type="button" className="picker-close" aria-label={words.close} onClick={onClose}>
            <X size={16} aria-hidden />
          </button>
        </div>
        <div className="picker-list" id="model-list" role="listbox" aria-label={words.list} ref={listRef}>
          {!rows.length && <div className="picker-empty">{chat.chatModels.length ? words.noMatch : words.noModels}</div>}
          {rows.map((row, i) => {
            if (row.type === "favorites") return <div key="favorites" className="g-row">★<span>Favorites</span></div>;
            if (row.type === "gateway")
              return (
                <button key={`g:${row.key}`} type="button" className="g-row" aria-expanded={!row.collapsed} onClick={() => toggle(row.key)}>
                  {row.collapsed ? <CaretRight size={11} /> : <CaretDown size={11} />}
                  <Plugs size={14} aria-hidden />
                  <span className="mono">{row.label}</span>
                  <span className="count">{words.groupCount(row.count)}</span>
                </button>
              );
            if (row.type === "provider")
              return (
                <button key={`p:${row.key}`} type="button" className="p-row" aria-expanded={!row.collapsed} onClick={() => toggle(row.key)}>
                  {row.collapsed ? <CaretRight size={10} /> : <CaretDown size={10} />}
                  <span className="mono">{row.direct ? words.direct : row.label}</span>
                  <span className="count">{row.count}</span>
                </button>
              );
            const m = row.model;
            const on = m.name === shown.model;
            return (
              <button
                key={`${i}:${m.name}`}
                id={`model-${i}`}
                data-row={i}
                type="button"
                role="option"
                aria-selected={on}
                aria-disabled={!editing}
                aria-label={m.name}
                className={`m-row${row.direct ? " direct" : ""}${i === cursor ? " active" : ""}`}
                onClick={() => {
                  setCursor(i);
                  choose(m);
                }}
                title={m.name}
              >
                <span className="mark">{on ? "●" : "○"}</span>
                <span className="id">{shortName(m)}</span>
                <span className="used">{usedBy(m.name)}{favorites && <Star on={starred(m.name)} toggle={() => favorites.toggle(m.name)} />}</span>
                <span className="ctx">{windowSize(m.context_window) || "—"}</span>
              </button>
            );
          })}
        </div>
        <div className="picker-detail mono" aria-live="polite">
          {rows[cursor]?.type === "model" ? detail((rows[cursor] as Extract<Row, { type: "model" }>).model, words) : "\u00a0"}
        </div>
        <div className="picker-variants">
          <div className="variant-row">
            <span className="label">{words.variant}</span>
            {variants.map((v) => (
              <button key={v} type="button" className="variant" aria-pressed={shown.variant === v} disabled={!editing} onClick={() => void chat.pickVariant(v)}>
                {v}
              </button>
            ))}
            {variants.length > 0 && (
              <button type="button" className="variant" aria-pressed={shown.variant === null} disabled={!editing} onClick={() => void chat.pickVariant(null)} title={words.offHint}>
                {words.off}
              </button>
            )}
            {!variants.length && <span className="muted">{words.noneOffered}</span>}
          </div>
          {variantDesc && <div className="variant-desc">{variantDesc}</div>}
        </div>
        <div className="picker-foot">
          {editing ? (
            <>
              <span className="mono">
                {overridden
                  ? words.overriddenFoot(agentText(tab))
                  : words.foot(agentText(tab), assigned ? words.source(assigned.source) : null, assigned?.source === "config")}
              </span>
              {overridden && (
                <button type="button" className="btn" onClick={() => void chat.backToConfig()}>
                  {words.backToConfig}
                </button>
              )}
            </>
          ) : (
            <>
              <span className="mono">{words.notActive(tab)}</span>
              <button type="button" className="btn" onClick={() => onSwitchAgent(tab)}>
                {words.switchTo(tab)}
              </button>
            </>
          )}
        </div>
        {chat.error && <div className="picker-foot" style={{ color: "var(--rd)" }}>{chat.error}</div>}
      </div>
    </div>
  );
}


/** In the tab subtitle, the model's own id (for example `claude-opus-5-5`). */
function tabModelName(name: string, models: ModelEntry[]): string {
  const m = models.find((x) => x.name === name);
  return m ? shortName(m) : name.split("/").pop() ?? name;
}

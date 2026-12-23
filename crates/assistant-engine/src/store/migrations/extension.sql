-- Registered migration 33; never edit it, add a new migration instead.
-- Extensions: programs the owner approved, each with its own data file outside this database.
-- An HTTP source was stored under the kind 'extension'; it takes its own name, 'source', and the
-- word goes to what the owner calls an extension. The two tables that check the kind are rebuilt,
-- with foreign keys off and checked again before the commit (`REBUILDS`).
CREATE TABLE definition_version_next (
    target_kind TEXT NOT NULL CHECK (target_kind IN ('workflow', 'persona', 'input', 'event_kind', 'source', 'extension')),
    target_id TEXT NOT NULL,
    version INTEGER NOT NULL CHECK (version > 0),
    content_hash TEXT NOT NULL CHECK (length(content_hash) > 0),
    definition TEXT NOT NULL,
    PRIMARY KEY (target_kind, target_id, version)
) STRICT;
INSERT INTO definition_version_next
    SELECT CASE target_kind WHEN 'extension' THEN 'source' ELSE target_kind END,
           target_id, version, content_hash, definition
    FROM definition_version;
DROP TABLE definition_version;
ALTER TABLE definition_version_next RENAME TO definition_version;

CREATE TABLE definition_change_next (
    id TEXT PRIMARY KEY NOT NULL,
    target_kind TEXT NOT NULL CHECK (target_kind IN ('workflow', 'persona', 'input', 'event_kind', 'source', 'extension')),
    target_id TEXT NOT NULL,
    base_version INTEGER,
    proposed_version INTEGER NOT NULL CHECK (proposed_version > 0),
    proposed_hash TEXT NOT NULL CHECK (length(proposed_hash) = 64 AND proposed_hash NOT GLOB '*[^0-9a-f]*'),
    FOREIGN KEY (target_kind, target_id, base_version)
        REFERENCES definition_version(target_kind, target_id, version),
    FOREIGN KEY (target_kind, target_id, proposed_version)
        REFERENCES definition_version(target_kind, target_id, version),
    UNIQUE (target_kind, target_id, proposed_version)
) STRICT;
INSERT INTO definition_change_next
    SELECT id, CASE target_kind WHEN 'extension' THEN 'source' ELSE target_kind END,
           target_id, base_version, proposed_version, proposed_hash
    FROM definition_change;
DROP TABLE definition_change;
ALTER TABLE definition_change_next RENAME TO definition_change;

-- The extensions the owner approved once. A removed one keeps its row and its versions: only its
-- folder goes. `checked_with` is the build of Bosco whose tests last passed on the active version.
CREATE TABLE extension (
    id TEXT PRIMARY KEY NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('enabled', 'suspended', 'removed')),
    definition_kind TEXT NOT NULL DEFAULT 'extension' CHECK (definition_kind = 'extension'),
    active_version INTEGER NOT NULL,
    reason TEXT,
    checked_with TEXT,
    CHECK ((state = 'suspended') = (reason IS NOT NULL)),
    FOREIGN KEY (definition_kind, id, active_version)
        REFERENCES definition_version(target_kind, target_id, version)
) STRICT;
-- The text of each file, once, by its SHA-256. A version names its files by these digests, so its
-- own one covers them all and a card stays light.
CREATE TABLE extension_file (
    sha256 TEXT PRIMARY KEY NOT NULL CHECK (length(sha256) = 64),
    text TEXT NOT NULL
) STRICT;
-- What the owner was told when a version was proposed, beside the version itself.
CREATE TABLE extension_proposal (
    id TEXT NOT NULL,
    version INTEGER NOT NULL,
    definition_kind TEXT NOT NULL DEFAULT 'extension' CHECK (definition_kind = 'extension'),
    sentence TEXT NOT NULL,
    evidence TEXT NOT NULL,
    conversation TEXT,
    PRIMARY KEY (id, version),
    FOREIGN KEY (definition_kind, id, version)
        REFERENCES definition_version(target_kind, target_id, version)
) STRICT;

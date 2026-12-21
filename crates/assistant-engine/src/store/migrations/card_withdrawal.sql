-- Registered migration 12; never edit it, add a new migration instead.
-- Why a card was withdrawn: a newer proposal replaced it, the workflow it would install appeared
-- since the proposal, its stored version no longer validates or matches, or its run was
-- cancelled. A persona reading its cards learns from this what became of its proposal.
-- A table of its own rather than a column of card: adding a column to card makes SQLite check
-- the table through a statement the migration authorizer refuses.
CREATE TABLE card_withdrawal (
    card_id TEXT PRIMARY KEY NOT NULL REFERENCES card(id),
    reason TEXT NOT NULL CHECK (reason IN ('replaced', 'stale_base', 'invalidated', 'run_cancelled'))
) STRICT;
-- Before this migration only a replacement left a trace (replaced_by); a card withdrawn for a
-- stale base, an invalidated version or a cancelled run looks the same, so it gets no reason
-- rather than a guessed one.
INSERT INTO card_withdrawal (card_id, reason)
    SELECT id, 'replaced' FROM card WHERE state = 'withdrawn' AND replaced_by IS NOT NULL;
CREATE TRIGGER card_withdrawal_of_withdrawn BEFORE INSERT ON card_withdrawal
WHEN (SELECT state FROM card WHERE id = NEW.card_id) IS NOT 'withdrawn'
BEGIN
    SELECT RAISE(ABORT, 'only a withdrawn card has a withdrawal reason');
END;

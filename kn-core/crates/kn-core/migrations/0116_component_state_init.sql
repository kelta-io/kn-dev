-- Kn-dev spec p2/43 R31: a component's state initializer, a closed enum of pure functions the
-- view runtime runs over the node's literal props and the clock before any source starts.
ALTER TABLE component ADD COLUMN state_init text CHECK (state_init IN ('date-range'));

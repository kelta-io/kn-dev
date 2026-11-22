-- `kn-notify.send` version 2 (kn-dev spec p6/06 C13): the caller's headers, stored with the
-- message and used by every delivery attempt, and the Message-ID fixed when it is queued.
-- kn-notify checks every value against its grammar before it is stored; the checks here keep a
-- header line break out whatever writes the row. `reply_to`, `from_address` and
-- `auto_submitted` are the email log's `replyTo`, `fromAddress` and `autoSubmitted`;
-- `in_reply_to`, `reference_ids` and `message_id` are not served.
ALTER TABLE notify.email_message
    ADD COLUMN reply_to text CHECK (char_length(reply_to) BETWEEN 3 AND 254 AND reply_to !~ E'[\\r\\n]'),
    ADD COLUMN from_name text CHECK (char_length(from_name) BETWEEN 1 AND 100 AND from_name !~ '[[:cntrl:]]'),
    ADD COLUMN from_address text CHECK (char_length(from_address) BETWEEN 3 AND 254 AND from_address !~ E'[\\r\\n]'),
    ADD COLUMN in_reply_to text CHECK (in_reply_to ~ '^<[!-;=?-~]{1,250}@[!-;=?-~]{1,250}>$'),
    ADD COLUMN reference_ids text CHECK (char_length(reference_ids) BETWEEN 5 AND 998 AND reference_ids ~ '^<[!-;=?-~]+>( <[!-;=?-~]+>){0,19}$'),
    ADD COLUMN auto_submitted text NOT NULL DEFAULT 'auto-generated'
        CHECK (auto_submitted IN ('auto-generated','auto-replied','no')),
    ADD COLUMN message_id text CHECK (char_length(message_id) BETWEEN 5 AND 998 AND message_id ~ '^<[!-;=?-~]+>$');

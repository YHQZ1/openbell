CREATE TABLE people (
    github_id bigint PRIMARY KEY,
    username text NOT NULL,
    account integer NOT NULL UNIQUE CHECK (account BETWEEN 1000 AND 999998 AND account % 2 = 0),
    has_bot boolean NOT NULL DEFAULT false,
    key_hash bytea CHECK (octet_length(key_hash) = 32),
    CHECK (key_hash IS NULL OR has_bot)
);

CREATE TABLE logins (
    token_hash bytea PRIMARY KEY CHECK (octet_length(token_hash) = 32),
    github_id bigint NOT NULL REFERENCES people (github_id) ON DELETE CASCADE,
    expires_at timestamptz NOT NULL
);

CREATE INDEX logins_expires_at ON logins (expires_at);

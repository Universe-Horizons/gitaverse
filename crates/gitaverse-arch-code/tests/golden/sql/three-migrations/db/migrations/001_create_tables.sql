-- The first tables; CREATE TABLE in a comment is not a table.
/* CREATE TABLE ghosts (id int); /* nested */ still a comment */
CREATE TABLE customers (
  id         BIGSERIAL PRIMARY KEY,
  email      VARCHAR(255) NOT NULL UNIQUE,
  name       TEXT,
  created_at TIMESTAMP WITH TIME ZONE NOT NULL DEFAULT now()
);

CREATE TABLE IF NOT EXISTS "Order" (
  "id"         BIGSERIAL,
  "customerId" BIGINT NOT NULL REFERENCES customers,
  "total"      NUMERIC(10, 2) NOT NULL DEFAULT 0,
  "note"       TEXT DEFAULT 'placeholder-value; not a statement',
  CONSTRAINT order_pk PRIMARY KEY ("id")
);

CREATE TABLE audit_log (
  id      SERIAL PRIMARY KEY,
  payload JSONB
);

CREATE FUNCTION touch() RETURNS trigger AS $body$
BEGIN
  NEW.updated_at = now(); -- CREATE TABLE inside a function body is not a table;
  RETURN NEW;
END;
$body$ LANGUAGE plpgsql;

CREATE TABLE payments (
  id         SERIAL PRIMARY KEY,
  order_id   BIGINT NOT NULL,
  provider   TEXT NOT NULL,
  reference  TEXT
);

ALTER TABLE payments
  ADD CONSTRAINT payments_order_fk FOREIGN KEY (order_id) REFERENCES "Order" ("id");

ALTER TABLE customers ADD COLUMN phone TEXT, ADD COLUMN country CHAR(2) NOT NULL DEFAULT 'ES';
ALTER TABLE payments ADD CONSTRAINT payments_reference_key UNIQUE (reference);
ALTER TABLE customers ALTER COLUMN name SET NOT NULL;

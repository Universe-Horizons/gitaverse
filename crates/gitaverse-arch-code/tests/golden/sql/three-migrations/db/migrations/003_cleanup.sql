ALTER TABLE customers DROP COLUMN IF EXISTS phone;
DROP TABLE IF EXISTS audit_log;
ALTER TABLE payments RENAME COLUMN provider TO gateway;

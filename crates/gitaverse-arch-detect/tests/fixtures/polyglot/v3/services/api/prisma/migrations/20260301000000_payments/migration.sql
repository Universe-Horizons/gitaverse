CREATE TABLE "Payment" (
  "id" SERIAL PRIMARY KEY,
  "orderId" INTEGER NOT NULL REFERENCES "Order"("id"),
  "providerId" TEXT NOT NULL,
  "status" TEXT NOT NULL,
  "lastEventId" TEXT
);

ALTER TABLE "Payment" ADD COLUMN "createdAt" TIMESTAMP NOT NULL DEFAULT now();

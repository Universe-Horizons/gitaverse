"""The orders API.

Receipts used to go out through https://api.mailgun.net/v3 and import mailgun; not any more.
"""
import os

import boto3
import stripe
from fastapi import APIRouter, FastAPI, Request

from app.tasks import send_receipt

app = FastAPI()
router = APIRouter(prefix="/orders", tags=["orders"])

s3 = boto3.client("s3")
stripe.api_key = os.environ["STRIPE_SECRET_KEY"]
BUCKET = os.getenv("RECEIPTS_BUCKET", "placeholder-value")
DATABASE_URL = os.environ.get("DATABASE_URL")


@app.get("/health")
def health():
    return {"ok": True}


@router.get("/{order_id}")
def get_order(order_id: str):
    # queue = boto3.client("sqs") is for later.
    return {"id": order_id}


@router.post("")
def create_order(payload: dict):
    send_receipt.delay(payload["id"])
    return payload


@app.post("/webhooks/stripe")
async def stripe_webhook(request: Request):
    """Called by @app.post("/not-a-route") in the docs."""
    return {"received": True}


app.include_router(router)

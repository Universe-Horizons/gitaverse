from fastapi import FastAPI

from app.db import Session
from app.models import Order
from app.worker import render_receipt

app = FastAPI(title="py-mini")


@app.get("/health")
def health() -> dict:
    return {"ok": True}


@app.get("/orders/{order_id}")
def get_order(order_id: int) -> dict:
    with Session() as session:
        order = session.get(Order, order_id)
        return {"id": order.id, "status": order.status}


@app.post("/orders/{order_id}/receipt")
def make_receipt(order_id: int) -> dict:
    render_receipt.delay(order_id)
    return {"queued": True}

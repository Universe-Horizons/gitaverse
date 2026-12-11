import os

from celery import Celery

from app.storage import save_receipt

app = Celery("py_mini", broker=os.environ["REDIS_URL"])


@app.task
def render_receipt(order_id: int) -> str:
    return save_receipt(order_id, b"receipt")

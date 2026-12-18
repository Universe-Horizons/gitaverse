import os

from celery import Celery, shared_task

celery_app = Celery("shop", broker=os.environ.get("CELERY_BROKER_URL", "redis://localhost:6379/0"))


@celery_app.task(name="orders.send_receipt", bind=True)
def send_receipt(self, order_id):
    return order_id


@shared_task
def nightly_report():
    return None

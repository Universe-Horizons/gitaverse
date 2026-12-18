import os

import boto3

s3 = boto3.client("s3")


def save_receipt(order_id: int, body: bytes) -> str:
    key = f"receipts/{order_id}.pdf"
    s3.put_object(Bucket=os.environ["RECEIPTS_BUCKET"], Key=key, Body=body)
    return key

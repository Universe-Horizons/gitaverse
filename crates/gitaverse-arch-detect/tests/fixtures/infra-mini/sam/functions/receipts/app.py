import json
import os

import boto3

table = boto3.resource("dynamodb").Table(os.environ["RECEIPTS_TABLE"])


def handler(event, context):
    receipt = json.loads(event["body"])
    table.put_item(Item=receipt)
    return {"statusCode": 201, "body": json.dumps({"id": receipt["id"]})}

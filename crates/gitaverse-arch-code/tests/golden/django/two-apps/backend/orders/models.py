from django.conf import settings
from django.db import models

from core.models import TimeStamped


class Order(TimeStamped):
    number = models.CharField(max_length=20, unique=True)


class Invoice(models.Model):
    number = models.CharField(max_length=20, unique=True)
    customer = models.ForeignKey("customers.Customer", on_delete=models.PROTECT)
    parent = models.ForeignKey("self", null=True, on_delete=models.CASCADE, db_column="parent_ref")
    tags = models.ManyToManyField("customers.Tag")
    owner = models.ForeignKey(settings.AUTH_USER_MODEL, on_delete=models.CASCADE)
    # legacy = models.ForeignKey(Legacy, on_delete=models.CASCADE)

    class Meta:
        db_table = "shop_invoices"


class InvoiceLine(models.Model):
    invoice = models.ForeignKey(Invoice, on_delete=models.CASCADE)
    amount = models.DecimalField(max_digits=10, decimal_places=2, null=True)

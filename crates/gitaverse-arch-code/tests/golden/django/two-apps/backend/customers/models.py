"""Customers, and the order each one likes best.

class Absent(models.Model): is only prose.
"""
from django.db import models


class Customer(models.Model):
    email = models.EmailField(unique=True)
    name = models.CharField(max_length=120)
    favourite_order = models.OneToOneField(
        "orders.Order",
        null=True,
        on_delete=models.SET_NULL,
        related_name="+",
    )

    class Meta:
        db_table = "customers"


class Tag(models.Model):
    label = models.SlugField(primary_key=True)

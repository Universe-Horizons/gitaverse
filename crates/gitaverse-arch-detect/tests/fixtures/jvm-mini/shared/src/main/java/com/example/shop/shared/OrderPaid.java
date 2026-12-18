package com.example.shop.shared;

/** The message the API sends when an order is paid. */
public record OrderPaid(String orderId, long amountCents) {
    /** The queue the message goes to. */
    public static final String QUEUE = "orders.paid";
}

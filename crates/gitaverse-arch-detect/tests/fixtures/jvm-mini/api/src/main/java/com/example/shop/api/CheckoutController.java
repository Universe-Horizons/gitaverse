package com.example.shop.api;

import com.stripe.Stripe;
import com.stripe.model.PaymentIntent;
import com.stripe.param.PaymentIntentCreateParams;
import org.springframework.web.bind.annotation.GetMapping;
import org.springframework.web.bind.annotation.PathVariable;
import org.springframework.web.bind.annotation.PostMapping;
import org.springframework.web.bind.annotation.RestController;

/** Checkout: a payment for an order. */
@RestController
public class CheckoutController {
    public CheckoutController() {
        Stripe.apiKey = System.getenv("STRIPE_SECRET_KEY");
    }

    @GetMapping("/health")
    public String health() {
        return "ok";
    }

    @PostMapping("/orders/{id}/checkout")
    public String checkout(@PathVariable String id) throws Exception {
        PaymentIntent intent = PaymentIntent.create(
            PaymentIntentCreateParams.builder().setAmount(1000L).setCurrency("eur").build());
        return intent.getClientSecret();
    }
}

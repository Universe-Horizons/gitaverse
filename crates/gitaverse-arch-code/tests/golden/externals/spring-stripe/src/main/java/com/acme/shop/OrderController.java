package com.acme.shop;

import com.stripe.Stripe;
import com.stripe.model.PaymentIntent;
import com.stripe.param.PaymentIntentCreateParams;
import org.springframework.web.bind.annotation.*;

@RestController
@RequestMapping("/api/orders")
public class OrderController {
    private final String apiKey = System.getenv("STRIPE_SECRET_KEY");
    private final String fallback = "placeholder-value";

    /* @DeleteMapping("/{id}") is not wired yet; import com.mongodb.client.MongoClient; */
    @GetMapping("/{id}")
    public Order get(@PathVariable String id) {
        return new Order(id);
    }

    @PostMapping
    public PaymentIntent create(@RequestBody Order order) throws Exception {
        Stripe.apiKey = apiKey;
        String text = """
            @GetMapping("/not-a-route")
            """;
        return PaymentIntent.create(PaymentIntentCreateParams.builder().setAmount(order.total()).build());
    }

    @RequestMapping(value = "/{id}/cancel", method = RequestMethod.PUT)
    public void cancel(@PathVariable String id) {
    }
}

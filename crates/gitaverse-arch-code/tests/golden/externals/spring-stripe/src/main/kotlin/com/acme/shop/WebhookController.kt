package com.acme.shop

import com.stripe.net.Webhook
import org.springframework.amqp.rabbit.core.RabbitTemplate
import org.springframework.web.bind.annotation.PostMapping
import org.springframework.web.bind.annotation.RequestBody
import org.springframework.web.bind.annotation.RequestMapping
import org.springframework.web.bind.annotation.RestController

/* A nested /* comment */ that still hides @PostMapping("/hidden") */
@RestController
@RequestMapping("/webhooks")
class WebhookController(private val rabbit: RabbitTemplate) {
    private val secret: String = System.getenv("STRIPE_WEBHOOK_SECRET") ?: "placeholder-value"

    @PostMapping("/stripe")
    fun stripe(@RequestBody payload: String): String {
        val note = """raw "text" with @GetMapping("/nope") inside"""
        Webhook.constructEvent(payload, note, secret)
        rabbit.convertAndSend("orders", payload)
        return "ok"
    }
}

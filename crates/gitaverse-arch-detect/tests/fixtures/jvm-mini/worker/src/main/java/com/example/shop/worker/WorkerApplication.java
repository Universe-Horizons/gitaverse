package com.example.shop.worker;

import com.example.shop.shared.OrderPaid;
import org.springframework.amqp.rabbit.annotation.RabbitListener;
import org.springframework.boot.SpringApplication;
import org.springframework.boot.autoconfigure.SpringBootApplication;

/** The worker: it ships what was paid for. */
@SpringBootApplication
public class WorkerApplication {
    public static void main(String[] args) {
        SpringApplication.run(WorkerApplication.class, args);
    }

    @RabbitListener(queues = OrderPaid.QUEUE)
    public void onPaid(OrderPaid message) {
        System.out.println("ship " + message.orderId());
    }
}

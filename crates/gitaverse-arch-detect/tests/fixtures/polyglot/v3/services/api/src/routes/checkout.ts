import { Router } from 'express';
import Stripe from 'stripe';
import { PrismaClient } from '@prisma/client';
import { emailQueue } from '../queue';

const prisma = new PrismaClient();
const stripe = new Stripe(process.env.STRIPE_SECRET_KEY as string);
export const checkoutRouter = Router();

checkoutRouter.post('/', async (req, res) => {
  try {
    const intent = await stripe.paymentIntents.create(
      { amount: req.body.amount, currency: 'eur' },
      { idempotencyKey: `order-${req.body.orderId}` },
    );
    await prisma.payment.create({
      data: { orderId: req.body.orderId, providerId: intent.id, status: 'pending' },
    });
    await emailQueue.add('receipt', { orderId: req.body.orderId });
    res.status(201).json({ clientSecret: intent.client_secret });
  } catch (err) {
    res.status(402).json({ error: 'payment failed' });
  }
});

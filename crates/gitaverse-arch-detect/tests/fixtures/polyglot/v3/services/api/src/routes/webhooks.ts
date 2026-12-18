import { Router } from 'express';
import Stripe from 'stripe';
import { PrismaClient } from '@prisma/client';

const prisma = new PrismaClient();
const stripe = new Stripe(process.env.STRIPE_SECRET_KEY as string);
export const webhooksRouter = Router();

webhooksRouter.post('/stripe', async (req, res) => {
  let event: Stripe.Event;
  try {
    event = stripe.webhooks.constructEvent(
      req.body,
      req.headers['stripe-signature'] as string,
      process.env.STRIPE_WEBHOOK_SECRET as string,
    );
  } catch (err) {
    return res.status(400).end();
  }
  const known = await prisma.payment.findFirst({ where: { lastEventId: event.id } });
  if (known) {
    return res.status(200).end();
  }
  await prisma.payment.updateMany({ where: { providerId: event.id }, data: { lastEventId: event.id } });
  res.status(200).end();
});

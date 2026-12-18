import { Router } from 'express';
import Stripe from 'stripe';

const stripe = new Stripe(process.env.STRIPE_SECRET_KEY as string);
export const webhooksRouter = Router();

webhooksRouter.post('/payments', async (req, res) => {
  stripe.webhooks.constructEvent(req.body, req.headers['stripe-signature'] as string, 'placeholder-value');
  res.status(200).end();
});

webhooksRouter.post('/github', async (_req, res) => res.status(202).end());

import Stripe from 'stripe';

const stripe = new Stripe(process.env.STRIPE_SECRET_KEY as string);

/* A charge used to go through 'https://api.paypal.com/v1/payments' here. */
export async function charge(amount: number) {
  return stripe.paymentIntents.create({ amount, currency: 'eur' });
}

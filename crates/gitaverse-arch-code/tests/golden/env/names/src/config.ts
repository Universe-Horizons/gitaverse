// process.env.COMMENTED_OUT is not read.
const port = Number(process.env.APP_PORT);
const db = process.env['DATABASE_URL'];
const { REDIS_URL, STRIPE_SECRET_KEY: stripeKey } = process.env;
const mode = import.meta.env.VITE_MODE;
const text = "process.env.IN_A_STRING";

export const config = { port, db, redis: REDIS_URL, stripeKey, mode, text };

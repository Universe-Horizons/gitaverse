import express from 'express';
import { authRouter } from './routes/auth';
import { ordersRouter } from './routes/orders';
import { checkoutRouter } from './routes/checkout';
import { webhooksRouter } from './routes/webhooks';

const app = express();
app.use('/webhooks', express.raw({ type: 'application/json' }), webhooksRouter);
app.use(express.json());
app.use('/auth', authRouter);
app.use('/orders', ordersRouter);
app.use('/checkout', checkoutRouter);

const port = Number(process.env.PORT);
app.listen(port, () => console.log('api listening'));

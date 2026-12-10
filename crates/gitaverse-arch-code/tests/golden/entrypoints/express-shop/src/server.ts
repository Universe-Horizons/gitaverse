import express from 'express';
import { ordersRouter } from './routes/orders';
import { webhooksRouter } from './routes/webhooks';

const app = express();
app.use('/webhooks', express.raw({ type: 'application/json' }), webhooksRouter);
app.use(express.json());
app.use('/orders', ordersRouter);

app.get('/health', (_req, res) => res.send('ok'));
// app.get('/commented-out', handler);

app.listen(Number(process.env.PORT));

import express from 'express';
import { authRouter } from './routes/auth';
import { ordersRouter } from './routes/orders';

const app = express();
app.use(express.json());
app.use('/auth', authRouter);
app.use('/orders', ordersRouter);

const port = Number(process.env.PORT);
app.listen(port, () => console.log('api listening'));

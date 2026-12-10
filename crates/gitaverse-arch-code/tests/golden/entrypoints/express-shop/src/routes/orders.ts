import { Router } from 'express';
import axios from 'axios';
import { emailQueue } from '../queue';

export const ordersRouter = Router();

ordersRouter.get('/', async (_req, res) => res.json([]));
ordersRouter.get('/:id', async (req, res) => res.json({ id: req.params.id }));
ordersRouter.post('/', async (req, res) => {
  await emailQueue.add('receipt', { order: req.body.id });
  const stock = await axios.get('/api/stock');
  res.status(201).json(stock.data);
});
ordersRouter.delete('/:id', async (_req, res) => res.status(204).end());

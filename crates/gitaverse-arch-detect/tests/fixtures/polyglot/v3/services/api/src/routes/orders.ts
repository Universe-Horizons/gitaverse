import { Router } from 'express';
import { PrismaClient } from '@prisma/client';

const prisma = new PrismaClient();
export const ordersRouter = Router();

ordersRouter.get('/', async (_req, res) => {
  res.json(await prisma.order.findMany({ include: { items: true } }));
});

ordersRouter.post('/', async (req, res) => {
  const order = await prisma.order.create({
    data: { userId: req.body.userId, items: { create: req.body.items } },
  });
  res.status(201).json(order);
});

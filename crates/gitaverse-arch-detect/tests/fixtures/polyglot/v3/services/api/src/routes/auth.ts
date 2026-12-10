import { Router } from 'express';
import bcrypt from 'bcryptjs';
import jwt from 'jsonwebtoken';
import { PrismaClient } from '@prisma/client';
import { emailQueue } from '../queue';

const prisma = new PrismaClient();
export const authRouter = Router();

authRouter.post('/signup', async (req, res) => {
  const hash = await bcrypt.hash(req.body.password, 10);
  const user = await prisma.user.create({ data: { email: req.body.email, passwordHash: hash } });
  await emailQueue.add('welcome', { to: user.email });
  res.status(201).json({ id: user.id });
});

authRouter.post('/login', async (req, res) => {
  const user = await prisma.user.findUnique({ where: { email: req.body.email } });
  if (!user || !(await bcrypt.compare(req.body.password, user.passwordHash))) {
    return res.status(401).end();
  }
  const token = jwt.sign({ sub: user.id }, process.env.JWT_SECRET as string);
  res.json({ token });
});

import { Worker } from 'bullmq';
import IORedis from 'ioredis';
import sendgrid from '@sendgrid/mail';

sendgrid.setApiKey(process.env.SENDGRID_API_KEY as string);
const connection = new IORedis(process.env.REDIS_URL as string, { maxRetriesPerRequest: null });

new Worker(
  'emails',
  async (job) => {
    await sendgrid.send({ to: job.data.to, from: 'shop@example.com', subject: job.name, text: 'Hello' });
  },
  { connection, concurrency: 5, settings: { backoffStrategy: () => 5000 } },
);

export const jobOptions = { attempts: 5, backoff: { type: 'exponential', delay: 1000 } };

import { Worker } from 'bullmq';

new Worker<{ order: string }>(
  'emails',
  async (job) => {
    console.log('sending', job.data.order);
  },
  { connection: { host: 'cache' } },
);

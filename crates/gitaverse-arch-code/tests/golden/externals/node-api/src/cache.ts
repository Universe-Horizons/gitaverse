import Redis from 'ioredis';

const fallback = 'redis://placeholder-value@localhost:6379';
export const cache = new Redis(process.env.REDIS_URL ?? fallback);

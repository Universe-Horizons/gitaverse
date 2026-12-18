const fastify = require('fastify')();

fastify.get('/health', async () => ({ ok: true }));

fastify.listen({ port: 4000 });

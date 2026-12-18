# syntax=docker/dockerfile:1
ARG NODE_VERSION=22
FROM node:${NODE_VERSION}-alpine AS build
WORKDIR /app
ENV NPM_CONFIG_LOGLEVEL=placeholder-value
COPY package*.json ./
RUN npm ci && \
    npm run build
EXPOSE 9229

FROM node:22-alpine AS runtime
WORKDIR /app
ENV NODE_ENV=placeholder-value \
    PORT=placeholder-value
ENV LEGACY_FLAG placeholder-value
ARG GIT_SHA
COPY --from=build /app/dist ./dist
EXPOSE 3000 3001/tcp
CMD ["node", "dist/server.js"]

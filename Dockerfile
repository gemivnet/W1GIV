# W1GIV: web app + Node API + nightly LoTW sync, with ARRL's TQSL for signing (run headless under Xvfb).

# ── tqsl-crq helper: built against tqsllib from the distro's trustedqsl package ─────────────────
FROM node:24-trixie-slim AS native
ARG TQSL_VERSION=2.8.1
ARG TQSL_SHA256=fed1ccb7b4cdf22ece32aa6e9b58c2245af1ad0b77483e3466b693af2c57e7a6
RUN apt-get update && apt-get install -y --no-install-recommends trustedqsl g++ curl ca-certificates \
  && rm -rf /var/lib/apt/lists/*
WORKDIR /src
# Headers only: the library itself is the packaged /usr/lib/trustedqsl/libtqsllib.so.
RUN curl -fsSLo tqsl.tar.gz https://deb.debian.org/debian/pool/main/t/trustedqsl/trustedqsl_${TQSL_VERSION}.orig.tar.gz \
  && echo "${TQSL_SHA256}  tqsl.tar.gz" | sha256sum -c - \
  && tar xzf tqsl.tar.gz --wildcards '*/src/*.h' && mv tqsl-*/src include
COPY native/tqsl-crq.cpp .
RUN g++ -O2 -Wall -Iinclude -o tqsl-crq tqsl-crq.cpp -L/usr/lib/trustedqsl -ltqsllib -Wl,-rpath,/usr/lib/trustedqsl

# ── app build ───────────────────────────────────────────────────────────────────────────────────
FROM node:24-trixie-slim AS build
RUN corepack enable
WORKDIR /app
COPY package.json yarn.lock .yarnrc.yml ./
RUN yarn install --immutable
COPY tsconfig.json ./
COPY src/ ./src/
COPY web/ ./web/
RUN yarn build && yarn workspaces focus --production

# ── runtime ─────────────────────────────────────────────────────────────────────────────────────
FROM node:24-trixie-slim
RUN apt-get update && apt-get install -y --no-install-recommends trustedqsl xvfb xauth ca-certificates tzdata \
  && rm -rf /var/lib/apt/lists/*
COPY --from=native /src/tqsl-crq /usr/local/bin/tqsl-crq
WORKDIR /app
COPY --from=build /app/node_modules ./node_modules
COPY --from=build /app/dist ./dist
COPY --from=build /app/web/dist ./web/dist
COPY package.json stations.example.yaml ./
RUN ln -s /app/dist/cli.js /usr/local/bin/w1giv && chmod +x /app/dist/cli.js
ENV NODE_ENV=production W1GIV_DATA=/data TQSLDIR=/data/tqsl PORT=8080 HOST=0.0.0.0
VOLUME /data
EXPOSE 8080
HEALTHCHECK --interval=60s --timeout=5s --start-period=20s CMD node -e "fetch('http://127.0.0.1:8080/healthz').then(r=>process.exit(r.ok?0:1)).catch(()=>process.exit(1))"
USER node
CMD ["node", "dist/cli.js", "serve"]

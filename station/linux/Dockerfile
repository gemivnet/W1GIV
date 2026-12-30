# W1GIV headless station: WSJT-X on a virtual display, the radio's sound card through PulseAudio, rigctld, and the
# station app that runs them. Build from the repo root: docker build -f station/linux/Dockerfile .
# WSJT-X is the official 3.0.2 build (GPL-3.0, github.com/WSJTX/wsjtx), checked against its published SHA-256. Its
# source and the source of the Hamlib it links (4.7.1, commit d042479) are attached to every W1GIV release.

FROM node:24-trixie-slim AS app
WORKDIR /src
COPY package.json yarn.lock .yarnrc.yml ./
RUN corepack enable && yarn install --immutable --mode=skip-build
COPY station ./station
COPY scripts/notices.mjs scripts/check-esbuild.mjs ./scripts/
ARG W1GIV_VERSION
# the notices cover what the bundle pulled in and Node; WSJT-X, Hamlib and the Debian packages carry theirs in
# /usr/share/doc/<package>/copyright
RUN W1GIV_VERSION=${W1GIV_VERSION} node station/build.mjs \
  && node scripts/notices.mjs --out station/dist/THIRD_PARTY_NOTICES.txt --meta station/dist/meta.json --node \
  && rm station/dist/meta.json

FROM node:24-trixie-slim
ARG TARGETARCH
# here too, so that every release takes Debian's fixes of its day instead of a cached layer
ARG W1GIV_VERSION
ARG WSJTX_VERSION=3.0.2
ARG WSJTX_SHA256_AMD64=a0a00ebb74f2159b45930be1b2694b22f1a83a802622cd1d2edacb7c11e80e15
ARG WSJTX_SHA256_ARM64=00f7ef17e6cc6c1bce639378ceddb960bd8db16a28d4cdf0f1ad8f519ec67b52
RUN set -eux; \
    case "${TARGETARCH:-amd64}" in \
      amd64) deb=wsjtx-${WSJTX_VERSION}-linux-x86_64.deb; sum=${WSJTX_SHA256_AMD64} ;; \
      arm64) deb=wsjtx-${WSJTX_VERSION}-linux-aarch64.deb; sum=${WSJTX_SHA256_ARM64} ;; \
      *) echo "no WSJT-X build for ${TARGETARCH}"; exit 1 ;; \
    esac; \
    apt-get update; apt-get upgrade -y; \
    apt-get install -y --no-install-recommends ca-certificates curl; \
    curl -fsSL -o /tmp/wsjtx.deb "https://github.com/WSJTX/wsjtx/releases/download/v${WSJTX_VERSION}/${deb}"; \
    echo "${sum}  /tmp/wsjtx.deb" | sha256sum -c -; \
    apt-get install -y --no-install-recommends /tmp/wsjtx.deb \
      xvfb xauth pulseaudio pulseaudio-utils dbus dbus-x11 at-spi2-core python3 python3-pyatspi \
      libqt5multimedia5-plugins fonts-dejavu-core x11-utils tini x11vnc procps; \
    rm -f /tmp/wsjtx.deb; apt-get purge -y curl; apt-get autoremove -y; rm -rf /var/lib/apt/lists/*; \
    rm -rf /usr/local/lib/node_modules /usr/local/bin/npm /usr/local/bin/npx /usr/local/bin/corepack \
      /usr/local/bin/yarn /usr/local/bin/yarnpkg /opt/yarn-v*; \
    useradd -m -u 1001 -G audio,dialout station; \
    mkdir -p /var/lib/w1giv-station /app; chown station:station /var/lib/w1giv-station
COPY --from=app /src/station/dist/ /app/
COPY station/linux/entrypoint.sh station/linux/pulse.pa /app/
COPY LICENSE LICENSE-EXCEPTION.txt /app/
ARG W1GIV_VERSION
ARG W1GIV_COMMIT
LABEL org.opencontainers.image.title="W1GIV station" \
      org.opencontainers.image.description="Headless WSJT-X station for a W1GIV server" \
      org.opencontainers.image.source="https://github.com/gemivnet/W1GIV" \
      org.opencontainers.image.licenses="AGPL-3.0-only AND GPL-3.0-or-later" \
      org.opencontainers.image.version="${W1GIV_VERSION}" \
      org.opencontainers.image.revision="${W1GIV_COMMIT}"
ENV W1GIV_STATION_HOME=/var/lib/w1giv-station W1GIV_STATION_ATSPI=/app/atspi.py DISPLAY=:99 \
    QT_LINUX_ACCESSIBILITY_ALWAYS_ON=1 QT_ACCESSIBILITY=1 HOME=/home/station
USER station
VOLUME ["/var/lib/w1giv-station", "/home/station"]
ENTRYPOINT ["/usr/bin/tini", "--", "/app/entrypoint.sh"]
CMD ["run"]

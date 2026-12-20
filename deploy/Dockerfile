# LagomCMS 3: one binary, plus the theme, the admin and the collection definitions.
#
#   podman build -f deploy/Dockerfile -t lagomcms3:<tag> .
#
# Everything the site writes lives in /data (see `paths()` in src/main.rs).
FROM docker.io/library/rust:1-bookworm AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY src src
COPY themes/code themes/code
RUN cargo build --release --locked

FROM docker.io/library/debian:bookworm-slim
# ca-certificates: the social sync and image copies talk https. sqlite3: importing LagomCMS 2 accounts.
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates sqlite3 && rm -rf /var/lib/apt/lists/* \
    && useradd --uid 1000 --create-home lagom && mkdir /data && chown lagom:lagom /data
WORKDIR /app
COPY --from=build /src/target/release/lagom /usr/local/bin/lagom
COPY themes themes
COPY admin/templates admin/templates
COPY admin/public admin/public
COPY collections collections
COPY starter starter
ENV LAGOM_ROOT=/data LAGOM_APP=/app LAGOM_BIND=0.0.0.0
USER lagom
EXPOSE 4702
CMD ["lagom", "serve", "4702"]

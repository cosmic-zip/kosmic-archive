FROM debian:bookworm-slim

RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates libsqlite3-0 \
    && rm -rf /var/lib/apt/lists/*

WORKDIR /app

COPY ./misc/kosmic-server /usr/local/bin/kosmic-server
RUN chmod +x /usr/local/bin/kosmic-server

ENTRYPOINT ["/usr/local/bin/kosmic-server"]
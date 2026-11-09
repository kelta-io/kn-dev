# The GitHub stand-in (spec p3/15 C17): server.mjs and its test-only certificates on Node 24, no
# other file and no dependency. The API listens on 443, which the node user binds only with
# `--sysctl net.ipv4.ip_unprivileged_port_start=0` (compose: `sysctls`); the admin API on 8080.
FROM node:24-alpine@sha256:a34ab6d7f6f4813f4d0c5469d74685604b962fbdbf5793a7bc7b4998ecb867c8

WORKDIR /stand-in
COPY server.mjs ./
COPY certs/ca.test-only.pem certs/github-stand-in.test-only.pem certs/github-stand-in-key.test-only.pem ./certs/
USER node
EXPOSE 443 8080
CMD ["node", "server.mjs"]

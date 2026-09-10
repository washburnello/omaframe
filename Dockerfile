# Pinned to Bazel 8.2.1 (matches .bazelversion) and nginx 1.27-alpine.
# Digests verified 2026-09-10 via the GCR / Docker Hub registry APIs.
FROM gcr.io/bazel-public/bazel:8.2.1@sha256:e45b3b77bf94e6eeb9a2a7151e4474f75247cc52501e5da6a24f976d71e10b14 as build
WORKDIR /build
COPY . .
RUN bazel build site/...

FROM nginx:1.27-alpine@sha256:65645c7bb6a0661892a8b03b89d0743208a18dd2f3f17a54ef4b76fb8e2f2a10
COPY --from=build /build/bazel-bin/site /usr/share/nginx/html
# Run unprivileged: the default port-80 listener is moved to 8080 first,
# since the nginx user cannot bind privileged ports.
RUN sed -i 's/listen\( *\)80;/listen\18080;/' /etc/nginx/conf.d/default.conf
USER nginx
EXPOSE 8080

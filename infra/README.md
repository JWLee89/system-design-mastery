# Infra: Docker Compose stacks (contract)

Everything runs locally with Docker Desktop (needs ~6 GB RAM for the biggest stack). Each stack is a
separate file in `infra/compose/`, started with `docker compose -f infra/compose/<name>.yml up -d`, and has a
`down` target that removes volumes (`docker compose -f ... down -v`). Ports are fixed so labs can refer to them.

| Stack file | Services (image family) | Host ports |
|---|---|---|
| `postgres.yml` | PostgreSQL 16 primary (`pg_stat_statements` on, `shared_buffers=256MB`) | 5432 |
| `postgres-replica.yml` | primary + 2 streaming replicas (async), pgbouncer | 5432 (primary), 5433, 5434, 6432 (pgbouncer) |
| `postgres-shards.yml` | 4 independent Postgres instances for manual sharding labs | 5501-5504 |
| `redis.yml` | Redis 7 single, Redis with replica + Sentinel x3 | 6379; 6380 replica; 26379-26381 |
| `redis-cluster.yml` | 6-node Redis Cluster (3 primaries, 3 replicas) | 7001-7006 |
| `haproxy.yml` | HAProxy fronting 4 `sdm backend` containers (config mounted from `infra/haproxy/`) | 8080, stats 8404 |
| `nginx.yml` | nginx reverse proxy/LB fronting the same 4 backends | 8081 |
| `kafka.yml` | Redpanda single node (Kafka API compatible) + console | 9092, 8082 |
| `observability.yml` | Prometheus, Grafana (provisioned dashboards), Loki optional, Jaeger | 9090, 3000, 16686 |
| `mongo.yml`, `cassandra.yml`, `clickhouse.yml`, `elasticsearch.yml`, `minio.yml` | one datastore each, for the "other stores" labs | 27017, 9042, 8123, 9200, 9000 |

Backends in containers: a `Dockerfile.sdm` in `infra/` builds `sdm` (multi-stage Rust build) so that `sdm backend` and
`sdm proxy` can run as containers; Compose service names `backend1..backend4`, `proxy-*`.

Database labs use `psql` and `pgbench` from the postgres image (`docker compose exec`) so the host needs only Docker.
`infra/scripts/` holds helper scripts (`load-users.sh` etc.) written in POSIX shell.

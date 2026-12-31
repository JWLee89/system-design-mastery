#!/bin/sh
# Streaming replica bootstrap: pg_basebackup from the primary on first start, then run as standby.
# Env: PRIMARY_HOST, SLOT_NAME (slot is pre-created by 01-replication.sh). Runs as root, drops to postgres.
set -e
export PGDATA=/var/lib/postgresql/data
if [ ! -s "$PGDATA/PG_VERSION" ]; then
  echo "replica: waiting for primary $PRIMARY_HOST"
  until PGPASSWORD=replicator pg_isready -h "$PRIMARY_HOST" -U replicator >/dev/null 2>&1; do sleep 1; done
  rm -rf "${PGDATA:?}"/*
  chown -R postgres:postgres "$PGDATA"; chmod 700 "$PGDATA"
  gosu postgres env PGPASSWORD=replicator pg_basebackup -h "$PRIMARY_HOST" -U replicator \
      -D "$PGDATA" -R -X stream -S "$SLOT_NAME"
fi
exec gosu postgres postgres -c hot_standby=on -c shared_preload_libraries=pg_stat_statements \
  -c shared_buffers=256MB "$@"

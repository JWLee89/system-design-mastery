#!/bin/sh
# Generates pgbouncer.ini from env and runs it. Env: DB_HOST, DB_PORT, DB_NAME, DB_USER, DB_PASSWORD,
# POOL_MODE (transaction|session|statement), DEFAULT_POOL_SIZE, MAX_CLIENT_CONN.
set -e
cd /tmp
cat > pgbouncer.ini <<INI
[databases]
${DB_NAME:-app} = host=${DB_HOST} port=${DB_PORT:-5432} dbname=${DB_NAME:-app}
[pgbouncer]
listen_addr = 0.0.0.0
listen_port = 6432
auth_type = plain
auth_file = /tmp/userlist.txt
pool_mode = ${POOL_MODE:-transaction}
default_pool_size = ${DEFAULT_POOL_SIZE:-20}
max_client_conn = ${MAX_CLIENT_CONN:-2000}
admin_users = ${DB_USER}
ignore_startup_parameters = extra_float_digits
INI
printf '"%s" "%s"\n' "$DB_USER" "$DB_PASSWORD" > userlist.txt
exec pgbouncer pgbouncer.ini

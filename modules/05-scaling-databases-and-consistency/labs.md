# Module 05 labs: replication, sharding, consistency, NoSQL

Twelve labs, each 1-3 hours. Every lab has a falsifiable expectation and a "Break it" step. All numbers marked
"hardware-dependent" are ranges from a typical laptop running Docker Desktop (a Linux VM with a virtual disk, so
fsync cost differs a lot from bare metal). Measure your own baseline in Lab 1 and judge every later lab against it.

All labs are language-agnostic. Where you must write code (a writer loop, a router), the lab states the behaviour
as HTTP, SQL, CLI or file contracts and gives an acceptance check; use any language, or shell.

## Conventions and common setup

Run everything from the repository root. Scratch data lives outside the repo in `/tmp/m05`.

```sh
(cd tools && cargo build --release)            # builds tools/target/release/sdm
export PATH="$PWD/tools/target/release:$PATH"
mkdir -p /tmp/m05

export REPL=infra/compose/postgres-replica.yml   # primary :5432, replica1 :5433, replica2 :5434, pgbouncer :6432
export SHARDS=infra/compose/postgres-shards.yml  # shard1..shard4 on :5501..:5504
export RC=infra/compose/redis-cluster.yml        # rc1..rc6 on :7001..:7006
export CASS=infra/compose/cassandra.yml
export MONGO=infra/compose/mongo.yml

# psql helpers (the host needs only Docker). User/password/db are app/app/app in every Postgres stack.
pq()  { docker compose -f "$REPL" exec -T primary  psql -U app -d app -X -q "$@"; }
pr1() { docker compose -f "$REPL" exec -T replica1 psql -U app -d app -X -q "$@"; }
pr2() { docker compose -f "$REPL" exec -T replica2 psql -U app -d app -X -q "$@"; }
psh() { n=$1; shift; docker compose -f "$SHARDS" exec -T "shard$n" psql -U app -d app -X -q "$@"; }
```

Docker Compose service names (`primary`, `replica1`, `shard1`, `rc1`, `cassandra`, `mongo`) and container names
(`sdm-pg-primary`, `sdm-pg-replica1`, `sdm-shard1`, `sdm-rc1`) are taken from the compose files in `infra/compose/`.
If a helper fails with "no such service", run `docker compose -f <file> ps --services` and adjust.

Shared schema (used by Labs 1, 2, 6, 8, and the project), file `/tmp/m05/schema.sql`:

```sql
CREATE TABLE IF NOT EXISTS orders (
  id          bigint      PRIMARY KEY,
  user_id     bigint      NOT NULL,
  status      text        NOT NULL,
  total_cents bigint      NOT NULL,
  currency    text        NOT NULL,
  created_at  timestamptz NOT NULL
);
```

Create the secondary index after the bulk load (it is 3-5x faster than loading with the index in place):
`CREATE INDEX orders_user_idx ON orders (user_id, id DESC);`

Data volume guidance used throughout:

| Path | Orders rows | Heap + 2 indexes (approx.) | Load time on a laptop (hardware-dependent) | Use for |
|---|---|---|---|---|
| Quick | 1M | 150-200 MB | 15-60 s | all labs, default |
| Medium | 20M | 3-4 GB | 10-30 min | Labs 1, 6, 8 when you want realistic cache misses |
| Full | 100M | 15-20 GB | 1-3 h | Lab 1 only, if disk allows; optional |

Rule of thumb for deciding the path: if the working set (table + indexes) is smaller than `shared_buffers`
(256 MB in `postgres-replica.yml`), you are measuring CPU and fsync, not I/O. Labs that care about cache misses say so.

Seeds used (so your results are reproducible): `--seed 42` for orders data, `--seed 7` for key traces, `--seed 11` for
secondary traces. Always record the seed next to your results.

---

## Lab 1: Single-node baseline with pgbench (measure before you scale)

**Goal.** Find what one Postgres 16 node does on your machine for point reads and small write transactions, so the
rest of the module's "when do I need more than one node" statements are anchored to your hardware.

**Prerequisites / setup.**

```sh
docker compose -f "$REPL" up -d primary
until docker compose -f "$REPL" exec -T primary pg_isready -U app -d app; do sleep 1; done
# Quick path: scale 10 (1M accounts rows, ~150 MB). Full path: scale 200 (20M rows, ~3 GB).
docker compose -f "$REPL" exec -T primary pgbench -i -s 10 -U app app
```

**Tasks.**
1. Select-only, 16 clients, 4 threads, 30 s: `docker compose -f "$REPL" exec -T primary pgbench -S -c 16 -j 4 -T 30 -P 5 -U app app`. Record tps and latency average.
2. Read-write TPC-B-like, same client count: `... pgbench -c 16 -j 4 -T 30 -P 5 -U app app`. Record tps, latency average.
3. Same as step 2 with `synchronous_commit=off`: `docker compose -f "$REPL" exec -T -e PGOPTIONS="-c synchronous_commit=off" primary pgbench -c 16 -j 4 -T 30 -U app app`.
4. Client sweep for step 2: `-c 1, 4, 16, 64, 128`. Plot tps and average latency against clients.
5. Cache sweep (select-only): re-initialize with `-s 300` (30M rows, about 4.5 GB, larger than `shared_buffers` 256 MB; needs about 6 GB free disk and several minutes) and repeat step 1.
6. Feed your step 4 numbers to the simulator to see the same hockey stick: `sdm sim queue --arrival-rate 800 --service-rate 1000 --servers 1 --duration 60s --seed 42`, then 900 and 990. Compare the shape (not the values) to your measured latency.

**What to measure.** `tps` (excluding connection time), `latency average` and `latency stddev` from pgbench; per client
count; `synchronous_commit` on/off ratio; select-only tps at scale 10 versus scale 300; `docker stats --no-stream` CPU
of the container during each run.

**Expected observations (hardware-dependent).**
* Select-only on cached data: roughly 15,000-100,000 tps (CPU-bound; scales with cores up to the client count).
* TPC-B-like read-write: roughly 1,000-10,000 tps; it is bound by commit fsync and WAL, not by CPU.
* `synchronous_commit=off` raises read-write tps by 1.3-3x on slow-fsync disks and by little on fast NVMe.
* Client sweep: tps rises, plateaus near the core count (or fsync limit), then flat or slightly falling, while average
  latency keeps growing roughly linearly past the plateau (queueing; Little's law: latency about clients / tps).
* Scale 300 select-only is slower than scale 10 by 1.5-5x because index and heap pages miss the cache.
* The sim curve is flat until utilization about 0.8 and then rises sharply; your measured latency vs clients should
  show the same elbow.

**Break it.** Run `pgbench -c 250` (above `max_connections=200`): expect `FATAL: sorry, too many clients already`.
Then run the same 250 clients through pgbouncer (transaction pooling, pool size 20), from inside the primary container where the
service name `pgbouncer` resolves:
`docker compose -f "$REPL" exec -T -e PGPASSWORD=app primary pgbench -S -c 250 -j 4 -T 20 -h pgbouncer -p 6432 -U app app`.
All 250 clients are admitted, at most 20 server connections do the work, and queueing moves into the pooler (watch
`pq -c "select count(*) from pg_stat_activity where datname = 'app'"` stay near 20). Record which resource saturates and what the
tail latency looks like compared with 16 direct clients.

**Reflection questions.**
1. At what client count did tps stop improving, and what resource was saturated (`docker stats`, `pg_stat_activity` wait events)?
2. If your production peak was 3x your measured read-write tps, which of batching, bigger node, replicas, sharding would you try first, and why?
3. Why does `synchronous_commit=off` give more benefit on some machines than others?

**Cleanup.** `docker compose -f "$REPL" down -v`

---

## Lab 2: Replication lag, read-your-writes and monotonic-reads violations, and the LSN-token fix

**Goal.** Create each replica-read anomaly on demand, measure how often it happens, and fix read-your-writes with a
per-session LSN token while observing the fallback cost.

**Prerequisites / setup.**

```sh
docker compose -f "$REPL" up -d
until pr2 -Atc "select pg_is_in_recovery()" | grep -q t; do sleep 1; done
pq -f /tmp/m05/schema.sql
sdm gen orders --count 1m --seed 42 --users 100000 --user-skew uniform --header --out /tmp/m05/orders-1m.csv
pq -c "\copy orders FROM STDIN WITH (FORMAT csv, HEADER true)" < /tmp/m05/orders-1m.csv
pq -c "CREATE INDEX orders_user_idx ON orders (user_id, id DESC)"
pq -c "ANALYZE orders"
```

Check that replication is healthy: `pq -c "select application_name, state, sync_state, replay_lag from pg_stat_replication"`
shows two rows in state `streaming`, `sync_state=async`.

**Tasks.**
1. Baseline: run 200 write-then-read cycles and count stale reads.
   ```sh
   stale=0
   for i in $(seq 1 200); do
     pq -c "UPDATE orders SET total_cents = $i WHERE id = 1"
     v=$(pr1 -Atc "SELECT total_cents FROM orders WHERE id = 1")
     [ "$v" = "$i" ] || stale=$((stale+1))
   done; echo "stale reads: $stale / 200"
   ```
2. Inject lag: `pr1 -c "SELECT pg_wal_replay_pause()"`. The replica keeps receiving WAL but stops applying it. Repeat step 1 (use 20 cycles). Observe 100% stale. Measure lag in bytes and seconds:
   `pr1 -c "SELECT pg_wal_lsn_diff(pg_last_wal_receive_lsn(), pg_last_wal_replay_lsn()) AS bytes_behind, now() - pg_last_xact_replay_timestamp() AS time_behind"`.
3. Monotonic reads: keep replica1 paused, resume nothing. Write an increasing counter on the primary (`UPDATE orders SET total_cents = $i WHERE id = 2`, once per second for 20 s), and each second read id 2 alternately from replica1 (stale) and replica2 (fresh). Count the times the value decreases between consecutive reads.
4. Fix read-your-writes with an LSN token. Behaviour to implement (shell is fine): after a write on the primary, capture the token with `pq -Atc "SELECT pg_current_wal_lsn()"` (a separate call after the write commits). A read must go to replica1 only when `pr1 -Atc "SELECT pg_last_wal_replay_lsn() >= '<token>'::pg_lsn"` returns `t`; poll up to 20 times at 50 ms intervals, then fall back to the primary and count the fallback.
   Acceptance: with replay resumed (`pr1 -c "SELECT pg_wal_replay_resume()"`), 200 cycles produce 0 stale reads and a fallback rate under 5%; with replay paused, 20 cycles produce 0 stale reads and a 100% fallback rate.
5. Measure the cost: time 200 token-guarded cycles (resumed) against 200 primary-only cycles.

**What to measure.** `stale_read_rate` (task 1, 2), `bytes_behind`, `time_behind`, `monotonic_violations` (task 3),
`fallback_rate` and extra latency of the token strategy (tasks 4, 5), primary read QPS added by fallbacks.

**Expected observations (hardware-dependent).**
* Task 1: 0-3 stale of 200 (each `docker exec` takes tens of milliseconds, far above normal replay delay of 1-10 ms).
  The point is that healthy lag hides the bug; do not conclude it is rare in production.
* Task 2: 100% stale; `bytes_behind` grows with write volume (tens of bytes to a few hundred bytes per tiny update
  plus WAL overhead, so kilobytes after 20 writes); `time_behind` grows linearly with wall clock because the last replayed
  transaction timestamp is frozen.
* Task 3: about half of the read pairs go backward in time once the counter has advanced (every fresh-then-stale pair).
* Task 4: 0 stale reads in both modes; the fallback rate with replay resumed is usually 0-2%.

**Break it.** Pause replay on both replicas (`pr1`, `pr2` -c "SELECT pg_wal_replay_pause()") and run the token-guarded
read loop at 20 reads/s from several shells. Observe that every read waits 1 s (20 polls x 50 ms) and then falls back,
so primary read load rises to the full read rate and read latency rises by the polling time: a stalled replica turns
into an overload of the primary. Then fix it by adding a circuit breaker to your reader (skip replicas for 10 s after 3
consecutive fallbacks) and show the added latency disappears while stale reads stay at 0.

**Reflection questions.**
1. Which of the three anomalies (RYW, monotonic reads, consistent prefix) did you reproduce, and which one needs more than one table or partition to show?
2. Why capture `pg_current_wal_lsn()` after the write rather than before? What is the weakest property the token still guarantees for a user on a second device?
3. What alert would have told you about the stalled replica before users did (bytes or time, and why a heartbeat table beats `now() - pg_last_xact_replay_timestamp()` on an idle primary)?

**Cleanup.** `docker compose -f "$REPL" down -v`

---

## Lab 3: Synchronous replication cost and the availability trap

**Goal.** Measure commit-latency cost of `remote_write`, `on` and `remote_apply`; add network delay with `sdm proxy`;
then show that a synchronous standby that dies stops all writes.

**Prerequisites / setup.** Fresh `postgres-replica.yml` stack (Lab 2 cleanup first). Give each replica a stable
`application_name` (the compose bootstrap leaves it as `walreceiver`):

```sh
docker compose -f "$REPL" up -d
for r in 1 2; do
  docker compose -f "$REPL" exec -T replica$r psql -U app -d app -X -q \
    -c "ALTER SYSTEM SET primary_conninfo = 'host=primary port=5432 user=replicator password=replicator application_name=replica$r'" \
    -c "SELECT pg_reload_conf()"
done
sleep 5
pq -c "select application_name, state, sync_state from pg_stat_replication"
```

If the `application_name` column still shows `walreceiver`, restart the replica containers
(`docker compose -f "$REPL" restart replica1 replica2`) and re-check; a changed `primary_conninfo` normally restarts
the WAL receiver on reload in Postgres 16.

```sh
pq -c "ALTER SYSTEM SET synchronous_standby_names = 'ANY 1 (replica1, replica2)'" -c "SELECT pg_reload_conf()"
docker compose -f "$REPL" exec -T primary pgbench -i -s 5 -U app app
```

**Tasks.**
1. For each of `off`, `local`, `remote_write`, `on`, `remote_apply`, run
   `docker compose -f "$REPL" exec -T -e PGOPTIONS="-c synchronous_commit=<mode>" primary pgbench -N -c 8 -j 4 -T 20 -U app app`
   and record tps and latency average.
2. Add delay: start two proxies on the host, one per replica path (`sdm proxy` listens on the host; replicas reach it via
   `host.docker.internal` on Docker Desktop; on Linux add `extra_hosts: ["host.docker.internal:host-gateway"]` to the
   replica services in a private copy of the compose file):
   ```sh
   sdm proxy --listen :6541 --upstream localhost:5432 --admin :6551 &
   sdm proxy --listen :6542 --upstream localhost:5432 --admin :6552 &
   for r in 1 2; do
     docker compose -f "$REPL" exec -T replica$r psql -U app -d app -X -q \
       -c "ALTER SYSTEM SET primary_conninfo = 'host=host.docker.internal port=654$r user=replicator password=replicator application_name=replica$r'" \
       -c "SELECT pg_reload_conf()"
   done
   curl -s -X POST localhost:6551/faults -d '{"latency_ms":20}'
   curl -s -X POST localhost:6552/faults -d '{"latency_ms":20}'
   ```
   Confirm both replicas are `streaming` again, then repeat task 1 for `local` and `on`.
3. Quorum benefit: delay only replica1 further (`curl -s -X POST localhost:6551/faults -d '{"latency_ms":200}'`) and re-run `on`. With `ANY 1` the commit waits for the fastest standby only.
4. Change to `FIRST 1 (replica1, replica2)` and re-run: now the slow priority standby is waited for.

**What to measure.** tps and average commit latency per mode and per injected delay; `pg_stat_replication`
`write_lag`, `flush_lag`, `replay_lag` while the load runs; wait events (`pg_stat_activity.wait_event = 'SyncRep'`).

**Expected observations (hardware-dependent).**
* `off` >= `local` > `remote_write` > `on` >= `remote_apply` in tps; on a local Docker network the extra cost of `on` over `local` is
  a fraction of a millisecond to a few milliseconds per commit (one container-to-container round trip plus the standby fsync).
* With 20 ms injected per direction, expect added commit latency near 20-40 ms for `on` (a WAL record travels one way
  and the acknowledgement returns the other way; how the proxy applies latency per direction is implementation
  specific, so record what you see), and tps for 8 clients near clients / latency, for example 8 / 0.045 about 180.
* Task 3: `ANY 1` hides the 200 ms standby (latency unchanged from task 2); `FIRST 1` adds roughly the slow standby's delay.
* `local` is unaffected by any injected delay.

**Break it.** Make the standbys unreachable: `curl -s -X POST localhost:6551/faults -d '{"partition":true}'` and the
same for 6552 (or `docker compose -f "$REPL" stop replica1 replica2`). Run `pgbench -N -c 4 -T 10` with `synchronous_commit=on`
and observe commits hang. In another shell show the waiters:
`pq -c "select pid, wait_event_type, wait_event, state from pg_stat_activity where wait_event = 'SyncRep'"`. Reads and
`local`-commit transactions still work. Recover by clearing the faults (`curl -s -X DELETE localhost:6551/faults`) or by
`pq -c "ALTER SYSTEM SET synchronous_standby_names = ''" -c "SELECT pg_reload_conf()"`, which releases the waiters
immediately and silently downgrades you to async: note what RPO you have just chosen.

**Reflection questions.**
1. Which configuration gives RPO = 0 and survives one standby failure? What does it cost?
2. Why can synchronous replication to exactly one standby lose data even though it is "synchronous"? (Hint: which node do you promote?)
3. What would you tell a product manager who wants "zero data loss" and "writes never block"?

**Cleanup.** `kill %1 %2` (the proxies), then `docker compose -f "$REPL" down -v`.

---

## Lab 4: Failover under load, RPO and RTO

**Goal.** Kill the primary under write load, promote a replica, and measure the data you lost (RPO, as a count of
acknowledged writes missing) and the time without write service (RTO). Compare promoting the most advanced replica to
promoting a lagging one.

**Prerequisites / setup.** Fresh `postgres-replica.yml` stack (async). Create the table and the acknowledged-writer
script. The writer inserts client-assigned ids, and prints an id to stdout only after its INSERT has returned
successfully; that stdout is the "acknowledged" ledger.

```sh
docker compose -f "$REPL" up -d
until pr2 -Atc "select pg_is_in_recovery()" | grep -q t; do sleep 1; done
pq -c "CREATE TABLE events (id bigint PRIMARY KEY, payload text NOT NULL DEFAULT 'x')"

cat > /tmp/m05/writer.sh <<'EOF'
#!/bin/sh
# usage: writer.sh START COUNT  -> emits a psql script that inserts ids START..START+COUNT-1 and echoes each acked id
awk -v s="$1" -v c="$2" 'BEGIN{for(i=s;i<s+c;i++){
  printf "INSERT INTO events(id) VALUES (%d);\n\\if :ERROR\n\\else\n\\echo %d\n\\endif\n", i, i }}'
EOF
chmod +x /tmp/m05/writer.sh
```

Behavior spec of the writer (implement your own in any language if you prefer; this shell version is the reference):
one connection, autocommit, one row per statement, record the id only after the commit returns, exit when the
connection is lost. The ledger is allowed to under-report acks (a lost last line) but never to over-report.

**Tasks.**
1. Start the writer against the primary, in the background, recording acks on the host:
   `/tmp/m05/writer.sh 1 5000000 | docker compose -f "$REPL" exec -T primary psql -U app -d app -X -At -q > /tmp/m05/acked.txt &`
   Let it run 10 s. Record the write rate: `wc -l < /tmp/m05/acked.txt` divided by seconds.
2. Make replica1 fall behind: `docker pause sdm-pg-replica1` (freezes the container, so it receives no WAL). Let writes continue 10 s. Note `T_pause`.
3. Kill the primary with no warning: `docker compose -f "$REPL" kill primary`. Note `T_kill=$(date +%s)`. The writer exits.
4. `docker unpause sdm-pg-replica1`. Compare positions and choose the candidate:
   `pr1 -Atc "select pg_last_wal_receive_lsn()"` and the same on `pr2`. The higher LSN is the most advanced.
5. Promote replica2 (the most advanced): `pr2 -Atc "SELECT pg_promote(wait => true)"`.
6. Measure RTO: run a second writer, ids from 100000001, against replica2 as the new primary
   (`... exec -T replica2 psql ...`), retrying the first insert every 100 ms until it succeeds. `RTO = T_first_write - T_kill`
   (take both times from `date +%s` for 1 s resolution). Record separately the time you spent typing; an automated
   failover script would have none, so also report "script RTO" = promote time + first write.
7. Measure RPO:
   ```sh
   pr2 -Atc "SELECT id FROM events WHERE id < 100000001 ORDER BY id" | sort > /tmp/m05/present.txt
   sort /tmp/m05/acked.txt > /tmp/m05/acked.sorted
   comm -23 /tmp/m05/acked.sorted /tmp/m05/present.txt | wc -l      # acknowledged but missing = lost writes
   comm -12 /tmp/m05/acked.sorted /tmp/m05/present.txt > /tmp/m05/both.txt
   sdm util checksum /tmp/m05/acked.sorted; sdm util checksum /tmp/m05/both.txt   # equal iff nothing acknowledged was lost
   ```
8. Repeat the whole experiment from `docker compose -f "$REPL" down -v` but promote replica1 (the stale one) in step 5.

**What to measure.** `ack_rate` (writes/s), `lost_acked_writes` (count), `RPO_seconds = lost / ack_rate`,
`RTO_seconds`, replica LSNs at decision time (`bytes_behind` of the stale one: `pg_wal_lsn_diff`), and the row
count on the promoted node.

**Expected observations (hardware-dependent).**
* `ack_rate`: 300-5,000 writes/s for one sequential autocommit writer.
* Promoting replica2: `lost_acked_writes` 0 to a few hundred (the unreplicated tail at SIGKILL, usually 0-50 with a
  caught-up replica; async makes nonzero possible but not certain). RPO under a second.
* Promoting replica1: `lost_acked_writes` is approximately `ack_rate x seconds paused`, so thousands to tens of
  thousands. `sdm util checksum` of `acked` and `both` differ. This is the price of promoting the wrong node.
* RTO with a human in the loop: 10-60 s; scripted promote plus first write: 1-5 s. A real system adds failure
  detection (tens of seconds for lease-based managers) and client redirection time on top.

**Break it.** Bring the old primary back: `docker compose -f "$REPL" start primary`. It starts as a primary on its old
timeline (nothing told it otherwise). Show two writable nodes: `pq -Atc "select pg_is_in_recovery()"` returns `f` and
so does `pr2`. Find the rows that exist only on the old primary (`comm` of the two id lists): these writes were
acknowledged to clients and now conflict with the new history. Check timelines:
`docker compose -f "$REPL" exec -T -u postgres primary pg_controldata /var/lib/postgresql/data | grep -i timeline`
(the old primary shows timeline 1, the promoted node timeline 2). This is the split-brain seed that Lab 5 explores.

**Reflection questions.**
1. What did you need to know to pick the right replica, and which part would be hardest to automate safely?
2. List the components of your RTO. Which dominate, and which would you shorten first?
3. Under what configuration would `lost_acked_writes` be provably 0 when promoting the right node?

**Cleanup.** `docker compose -f "$REPL" down -v; rm -f /tmp/m05/acked* /tmp/m05/present.txt /tmp/m05/both.txt`

---

## Lab 5: Split brain and fencing tokens

**Goal.** Produce a real split brain with a partitioned health check, quantify the diverged history, then show that a
fencing token checked by the downstream resource rejects a paused ex-leader.

**Prerequisites / setup.** Fresh `postgres-replica.yml` stack with the `events` table and `writer.sh` from Lab 4. Part B
also needs a shared resource: `docker compose -f "$SHARDS" up -d shard1` (port 5501). The stacks use disjoint ports and
can run side by side.

**Tasks, part A (split brain).**
1. Start a monitor proxy in front of the primary and a health-check loop that treats three consecutive failures as "primary dead" and promotes replica1:
   ```sh
   sdm proxy --listen :5440 --upstream localhost:5432 --admin :5441 &
   cat > /tmp/m05/monitor.sh <<'EOF'
   #!/bin/sh
   fails=0
   while :; do
     if docker compose -f "$REPL" exec -T replica2 pg_isready -h host.docker.internal -p 5440 -t 1 >/dev/null; then fails=0; else fails=$((fails+1)); fi
     if [ "$fails" -ge 3 ]; then
       docker compose -f "$REPL" exec -T replica1 psql -U app -d app -X -Atc "SELECT pg_promote(wait => true)"; date +%s > /tmp/m05/promoted_at; exit 0
     fi
     sleep 1
   done
   EOF
   chmod +x /tmp/m05/monitor.sh; /tmp/m05/monitor.sh &
   ```
2. Start writer WA (ids from 1) directly against the primary (port 5432, not through the proxy). Let it run 10 s.
3. Partition only the monitor's path: `curl -s -X POST localhost:5441/faults -d '{"partition":true}'`. Within about 3-6 s the monitor promotes replica1 while the old primary is healthy and still taking WA's writes.
4. Start writer WB (ids from 1000000001) against replica1 (the new primary). Run both for 15 s, then stop both writers.
5. Quantify the divergence: ids acknowledged by WA after `promoted_at` exist only on the old primary; ids from WB exist only on the new one. Compute `lost_if_old_discarded` as the number of WA ids present on the old primary but absent on replica1, and `lost_if_new_discarded` as WB's count. Run `sdm util checksum` on both id lists to show the two histories differ.
6. Reconciliation attempt: you cannot simply re-attach the old primary as a replica; `pg_rewind` needs data checksums or `wal_log_hints`, which this stack does not enable, so the only way back is to discard the old primary and re-clone it. State how many acknowledged writes that discards.

**Tasks, part B (fencing token on a shared resource).**
1. On shard1 (the shared resource, independent of both leaders):
   ```sql
   CREATE TABLE lease    (id int PRIMARY KEY, token bigint NOT NULL);
   CREATE TABLE resource (id int PRIMARY KEY, max_token bigint NOT NULL, value text NOT NULL);
   INSERT INTO lease VALUES (1, 0);
   INSERT INTO resource VALUES (1, 0, 'init');
   ```
2. Terminal A ("old leader"): acquire a token, then stall (simulating a long GC pause or VM freeze):
   `UPDATE lease SET token = token + 1 WHERE id = 1 RETURNING token;` (returns 1), then wait 30 s.
3. Terminal B ("new leader", the lease expired): `UPDATE lease SET token = token + 1 WHERE id = 1 RETURNING token;` (returns 2), then write with the fence:
   `UPDATE resource SET value = 'from-B', max_token = 2 WHERE id = 1 AND max_token <= 2;` (reports `UPDATE 1`).
4. Terminal A wakes and writes, first unfenced then fenced:
   `UPDATE resource SET value = 'from-A' WHERE id = 1;` (succeeds, silently overwriting the newer leader), then reset the value to `from-B` and try
   `UPDATE resource SET value = 'from-A', max_token = 1 WHERE id = 1 AND max_token <= 1;` (reports `UPDATE 0`: rejected).

**What to measure.** Count of acknowledged writes that exist on only one history; time from partition to promotion
(`promoted_at` minus the partition time); number of rows rejected by the fence.

**Expected observations (hardware-dependent).**
* Part A: promotion 3-6 s after the partition (three 1 s checks plus overhead); both writers report 100% success, because
  neither node knows about the other. Divergent acknowledged writes on each side are about `rate x seconds`, so hundreds to tens of thousands.
* Part B: the unfenced write overwrites `from-B`; the fenced write reports 0 rows. The shared resource, not the
  leader's belief about its own lease, enforces correctness.

**Break it.** Put the lease TTL smaller than the pause: in part B step 2 use a pause longer than the lease and show
that a lease check done by the old leader before starting its (slow) operation does not help, only the check at the resource
does. Then remove the `max_token` comparison from the fenced statement (`WHERE id = 1`) and observe the same overwrite
as the unfenced case: a token that nobody checks is decoration.

**Reflection questions.**
1. Which fencing options exist for Postgres failover when the resource is the database itself (hint: the database is both leaders)? What do STONITH and a read-only default (`default_transaction_read_only`) buy you, and what do they require?
2. Where do Raft's term number and Postgres's timeline id play the role of the token?
3. Why does a two-node cluster with an automatic failover script and no third vote cause exactly what you saw?

**Cleanup.** `kill %1 %2; docker compose -f "$REPL" down -v; docker compose -f "$SHARDS" down -v`

---

## Lab 6: Sharding placement schemes, imbalance and key movement

**Goal.** Quantify how hash-mod, range, consistent hashing, rendezvous and jump hash differ in balance and in how
many keys move when a node is added, then build a 4-shard layout on real Postgres instances and measure imbalance
under uniform and skewed data.

**Prerequisites / setup.** `docker compose -f "$SHARDS" up -d`. Quick path 1M orders (medium path: 20M).

```sh
for n in 1 2 3 4; do psh $n -f /tmp/m05/schema.sql; done
sdm gen orders --count 1m --seed 42 --users 100000 --user-skew uniform --header --out /tmp/m05/orders-uniform.csv
sdm gen orders --count 1m --seed 42 --users 100000 --user-skew zipf:1.1 --header --out /tmp/m05/orders-zipf.csv
```

**Tasks, part A (simulation).**
1. For each scheme run the add-a-node experiment on 1M keys, uniform keys, and record imbalance and fraction moved:
   `for s in mod range consistent rendezvous jump; do echo "== $s"; sdm sim shard --nodes 4 --scheme $s --keys 1000000 --add-node --seed 42; done`
2. Consistent hashing vnode sweep: `for v in 1 4 16 64 256; do sdm sim shard --nodes 4 --scheme consistent --vnodes $v --keys 1000000 --add-node --seed 42; done`.
3. Same schemes with skewed keys: add `--dist zipf:1.1` to step 1. Observe that imbalance of load (not key count) is the same order for all schemes.
4. Remove a node: `sdm sim shard --nodes 4 --scheme consistent --vnodes 64 --keys 1000000 --remove-node 2 --seed 42`.

**Tasks, part B (real shards).** Placement rule used here and in the project: `slot = user_id % 4096`,
`shard = slot % 4`, which equals `user_id % 4` since 4 divides 4096; shard index 0..3 maps to `shard1..shard4`.
1. Split and load:
   ```sh
   for f in uniform zipf; do
     awk -F, -v f=$f 'NR==1{next}{print > ("/tmp/m05/" f "-s" ($2 % 4) ".csv")}' /tmp/m05/orders-$f.csv
   done
   for i in 0 1 2 3; do
     psh $((i+1)) -c "TRUNCATE orders"
     psh $((i+1)) -c "\copy orders FROM STDIN WITH (FORMAT csv)" < /tmp/m05/uniform-s$i.csv
   done
   ```
2. Row counts per shard (`SELECT count(*) FROM orders`) for the uniform load, then repeat with the zipf files. Compute `max/mean` of rows per shard.
3. Find who is hot: `cut -d, -f2 /tmp/m05/orders-zipf.csv | sort | uniq -c | sort -rn | head -5`.
4. Single-shard versus scatter-gather: after `CREATE INDEX orders_user_idx ON orders (user_id, id DESC)` on every shard, time `SELECT * FROM orders WHERE user_id = 4 ORDER BY id DESC LIMIT 20` on its owning shard (`psh 1 -c "\timing on" -c "..."`), then time `SELECT status, count(*), sum(total_cents) FROM orders GROUP BY status` on all four shards in parallel (four background `psh` calls) and note the wall time of the slowest.

**What to measure.** `moved_fraction` and `max/mean` for each scheme (part A); rows per shard and `max/mean` of rows (part B);
top-5 user shares; timings for single-shard and 4-way aggregate.

**Expected observations.**
* `mod`: about 80% of keys move for 4 to 5 nodes (only residues 0-3 of each period of 20 stay put: 4/20 stay).
  `consistent` with 1 vnode: max/mean around 1.5-3 and a movement fraction that varies a lot with the hash (anywhere from
  about 10% to 50%). With 64-256 vnodes max/mean falls toward 1.05 and movement approaches 20%. `rendezvous` and `jump`: about 20%
  moved and max/mean near 1.0. `range`: depends on how the simulator splits the range; record what you see and explain it.
* Zipf keys: max/mean of load stays well above 1 for every scheme (hash balances keys, not traffic).
* Part B uniform: each shard 25% +/- 0.3% of rows. Zipf with s=1.1 over 100k users: one user owns roughly 10-15% of
  all rows (1/H where H is the generalized harmonic number, about 7.4 for these parameters), so the shard owning it holds
  about 31-37% of rows (max/mean 1.25-1.5) and the others about 21-23%. Expect the hottest ids to be low ids.
* Aggregate across 4 shards: wall time is the slowest shard's time, a bit above the mean shard time.

**Break it.** (1) Insert order 999999999 for user 5 into the wrong shard (`psh 1`, since user 5 belongs to shard index 1):
`INSERT INTO orders VALUES (999999999, 5, 'pending', 1, 'USD', now())`. Detect it with the ownership check
`SELECT count(*) FROM orders WHERE user_id % 4 <> 0` on shard1 (expect 1). (2) Insert the same id 999999998 into two
shards: both succeed because primary keys are per shard. Show it with `psh 1 -Atc "select id from orders"` and
the other shards, merged with `sort | uniq -d`. Conclusion: global uniqueness needs id allocation designed in.

**Reflection questions.**
1. What does the skew experiment say about "just add more shards" for a hot user?
2. Which scheme would you choose for a cluster that doubles every year, and why is `hash(key) mod N` unacceptable there?
3. Which queries in the orders schema are single-shard and which scatter, given `user_id` as shard key?

**Cleanup.** `docker compose -f "$SHARDS" down -v; rm -f /tmp/m05/*-s?.csv`

---

## Lab 7: Hot key, hot shard, and salting

**Goal.** See that more shards worsen the imbalance caused by one hot key, then show that salting spreads both the
traffic share and a real single-row write bottleneck.

**Prerequisites / setup.** `docker compose -f "$SHARDS" up -d shard1`.

**Tasks, part A (traffic shares).**
1. Generate a Zipf key trace: `sdm gen keys --keyspace 1000000 --dist zipf:1.0 --read-ratio 0.95 --count 5m --seed 7 --no-header --out /tmp/m05/keys.csv` (columns `ts_offset_ms,op,key`).
2. Per-shard share for S shards, with shard = key mod S:
   ```sh
   for S in 4 16 64; do
     awk -F, -v S=$S '{c[$3 % S]++; n++} END{m=0; for(i in c) if(c[i]>m) m=c[i]; printf "S=%d max/mean=%.2f hottest-shard-share=%.1f%%\n", S, m/(n/S), 100*m/n}' /tmp/m05/keys.csv
   done
   ```
3. Top key share: `cut -d, -f3 /tmp/m05/keys.csv | sort | uniq -c | sort -rn | head -3`.
4. Salting: treat the single hottest key (take it from step 3) as `K` and spread its requests over `m` salted sub-keys:
   ```sh
   for m in 1 4 16; do
     awk -F, -v S=16 -v m=$m -v K=<hot key from step 3> 'BEGIN{srand(11)} {k=$3; if (k==K) k=k+int(rand()*m); c[k % S]++; n++}
       END{mx=0; for(i in c) if(c[i]>mx) mx=c[i]; printf "salt m=%d max/mean=%.2f\n", m, mx/(n/S)}' /tmp/m05/keys.csv
   done
   ```
   (Salting by adding offsets to the key is a stand-in for `K#0..K#m-1` placed on different shards.)

**Tasks, part B (real write contention).**
1. On shard1: `CREATE TABLE counters (id int PRIMARY KEY, n bigint NOT NULL DEFAULT 0); INSERT INTO counters SELECT g, 0 FROM generate_series(0,15) g;`
2. Create two pgbench scripts inside the container:
   ```sh
   docker compose -f "$SHARDS" exec -T shard1 sh -c 'echo "UPDATE counters SET n = n + 1 WHERE id = 0;" > /tmp/hot.sql'
   docker compose -f "$SHARDS" exec -T shard1 sh -c 'printf "\\\\set s random(0,15)\nUPDATE counters SET n = n + 1 WHERE id = :s;\n" > /tmp/salted.sql'
   ```
3. Run each for 20 s with 32 clients: `docker compose -f "$SHARDS" exec -T shard1 pgbench -n -f /tmp/hot.sql -c 32 -j 4 -T 20 -U app app` and the same with `/tmp/salted.sql`. Record tps and latency average.
4. Verify no increment was lost: `SELECT sum(n) FROM counters` over all 16 rows must equal the sum of the "number of transactions actually processed" lines of the two runs (the hot run wrote only id 0; the salted run wrote all ids).

**What to measure.** `max/mean` and hottest-shard share per S and per m (part A); tps and latency for hot versus
salted (part B); lock waits in `pg_stat_activity`.

**Expected observations (hardware-dependent).**
* Top key share for Zipf s=1.0 over 1M keys is about 7% (1/H, H about 14.4). With 4 shards the hottest shard carries about 30% (max/mean about 1.2);
  with 16 shards about 2.0; with 64 shards about 5.4, because the hot key's 7% is a fixed floor while mean falls as 1/S.
  Add shards and the imbalance gets worse.
* Salting with m=16 brings max/mean at S=16 close to 1.1-1.3 (remaining skew from the next-hottest keys).
* Part B: the hot single-row update serializes on the row lock: roughly 300-10,000 tps, with latency about clients/tps.
  The 16-row salted run is 3-15x higher (a reference run on an Apple-silicon laptop gave about 4,900 versus 31,900 tps, a ratio of 6.5) until it hits CPU or WAL limits.
* The salted layout needs `SELECT sum(n)` to read: reads cost m times as much.

**Break it.** Open a session and hold the hot row: `BEGIN; UPDATE counters SET n = n WHERE id = 0;` and leave it idle.
Start the hot-run and the salted-run again: the hot run's tps goes to 0 and all clients wait (`select wait_event_type, wait_event,
count(*) from pg_stat_activity group by 1,2` shows `Lock / transactionid`); the salted run loses roughly 1/16 of its
transactions (those that picked id 0) and the rest continue. `ROLLBACK` the holder to recover.

**Reflection questions.**
1. Why can no placement function fix a single hot key? What are your options in order of preference?
2. What does salting cost on the read side, and for which kinds of data does it not apply (hint: uniqueness, ordering)?
3. What metrics would you export from the router to detect a hot shard before the pager does?

**Cleanup.** `docker compose -f "$SHARDS" down -v; rm -f /tmp/m05/keys.csv`

---

## Lab 8: Online data movement with logical replication, verified by checksums

**Goal.** Move a third of one shard's slots to another instance while writes continue, using a snapshot plus change
stream, verify with per-slot checksums, cut over, and clean up. Then break it with silent corruption and a stalled consumer.

**Prerequisites / setup.** Quick path: 1M orders. Two instances play "old shard" (shard1) and "new shard" (shard2).

```sh
docker compose -f "$SHARDS" up -d shard1 shard2
for n in 1 2; do
  psh $n -c "ALTER SYSTEM SET wal_level = 'logical'"
done
docker compose -f "$SHARDS" restart shard1 shard2
until psh 1 -Atc "show wal_level" | grep -q logical && psh 2 -Atc "show wal_level" | grep -q logical; do sleep 1; done
for n in 1 2; do psh $n -f /tmp/m05/schema.sql; done
sdm gen orders --count 1m --seed 42 --users 100000 --user-skew uniform --header --out /tmp/m05/orders-1m.csv
awk -F, 'NR>1 && ($2 % 4)==0' /tmp/m05/orders-1m.csv > /tmp/m05/slice0.csv     # shard1's quarter, about 250k rows
psh 1 -c "\copy orders FROM STDIN WITH (FORMAT csv)" < /tmp/m05/slice0.csv
psh 1 -c "CREATE INDEX orders_user_idx ON orders (user_id, id DESC)"
psh 1 -c "ALTER TABLE orders REPLICA IDENTITY FULL"
psh 1 -c "CREATE SEQUENCE new_id START 1000000000"
```

The "moving set" is the slots `s` (with `s = user_id % 4096`) for which `((s / 4) % 3) = 0`, about a third of the shard's
slots, expressed as a publication row filter. (A filter on `user_id` works for UPDATE and DELETE here only because
`REPLICA IDENTITY FULL` ships the whole old row; with the default identity the publisher would reject updates.)

Per-slot checksum query (the same text must be run on both sides), saved as `/tmp/m05/slotsum.sql`:

```sql
SELECT (user_id % 4096) AS slot,
       count(*) AS n,
       bit_xor(('x' || substr(md5(o::text), 1, 16))::bit(64)::bigint) AS xr,
       sum(('x' || substr(md5(o::text), 17, 8))::bit(32)::bigint)    AS sm
FROM orders o
WHERE ((user_id % 4096) / 4) % 3 = 0
GROUP BY 1 ORDER BY 1;
```

Writers: a pgbench script that updates and inserts only rows of shard1 users (user ids that are multiples of 4).

```sh
docker compose -f "$SHARDS" exec -T shard1 sh -c 'cat > /tmp/w.sql' <<'EOF'
\set u random(1, 25000) * 4
UPDATE orders SET status = 'shipped', total_cents = total_cents + 1 WHERE id = (SELECT min(id) FROM orders WHERE user_id = :u);
INSERT INTO orders VALUES (nextval('new_id'), :u, 'pending', 1000, 'USD', now());
EOF
```

**Tasks.**
1. Start 8 writers for 10 minutes (background): `docker compose -f "$SHARDS" exec -T shard1 pgbench -n -f /tmp/w.sql -c 8 -j 4 -T 600 -R 200 -U app app &` (`-R 200` rate-limits to 200 transactions/s).
2. Create the publication on shard1 and the subscription on shard2:
   ```sh
   psh 1 -c "CREATE PUBLICATION mv FOR TABLE orders WHERE (((user_id % 4096) / 4) % 3 = 0)"
   psh 2 -c "CREATE SUBSCRIPTION mv CONNECTION 'host=shard1 port=5432 dbname=app user=app password=app' PUBLICATION mv"
   ```
3. Watch the initial copy and the catch-up: on shard2 `SELECT srrelid::regclass, srsubstate FROM pg_subscription_rel` (`r` = ready), and on shard1
   `SELECT slot_name, active, pg_wal_lsn_diff(pg_current_wal_lsn(), confirmed_flush_lsn) AS lag_bytes FROM pg_replication_slots`.
4. When the state is `r` and `lag_bytes` stays under about 1 MB, run the checksum on both sides under live writes and compare. Expect transient differences (rows in flight); repeat until two consecutive runs on a quiet moment match.
5. Cutover rehearsal: freeze writes to the table on shard1 (the writers will queue; `BEGIN; LOCK TABLE orders IN EXCLUSIVE MODE;` in a session that stays open, or stop pgbench), wait for `lag_bytes = 0`, run `slotsum.sql` on both sides and diff:
   `psh 1 -Atc "$(cat /tmp/m05/slotsum.sql)" > /tmp/m05/src.sum; psh 2 -Atc "$(cat /tmp/m05/slotsum.sql)" > /tmp/m05/dst.sum; diff /tmp/m05/src.sum /tmp/m05/dst.sum && echo MATCH`.
   Run `sdm util checksum` on both files as a one-line summary. Then `DROP SUBSCRIPTION mv` on shard2 (drops the slot on shard1), commit the freeze (release the lock), and record the freeze duration.
6. Cleanup of the moved slots on shard1 in small batches (loop until 0 rows deleted):
   `psh 1 -Atc "DELETE FROM orders WHERE id IN (SELECT id FROM orders WHERE ((user_id % 4096) / 4) % 3 = 0 LIMIT 10000) RETURNING 1" | wc -l`. Watch replication or WAL volume stay flat compared with one big `DELETE`.

**What to measure.** time for initial copy of about 83k moving rows (hardware-dependent: seconds), `lag_bytes` over
time, writes applied during the move, freeze duration at cutover, mismatching slots in the checksum diff (must be 0
at the end), rows deleted per batch.

**Expected observations (hardware-dependent).**
* About 1/3 of shard1's 250k rows, roughly 83k, move; the copy completes in seconds to a few minutes. `lag_bytes`
  spikes during the initial copy and returns to near 0 afterward.
* During live writes the two checksum outputs differ in a handful of slots (rows in flight); after the freeze and a
  drained slot they are identical (MATCH, `n` equal per slot).
* The freeze at cutover is hundreds of milliseconds to a few seconds when lag is near zero, and grows linearly with
  lag at freeze time. The shape matters: the freeze is dominated by how far behind the stream is, so make the stream
  drain before freezing.

**Break it.**
1. Silent corruption: before cutover, on shard2 run `UPDATE orders SET total_cents = total_cents + 1 WHERE id = (SELECT min(id) FROM orders WHERE user_id = 12)`. (User 12 is in the moving set: slot 12, and `(12 / 4) % 3 = 0`.) The stream continues to look healthy (no error, `lag_bytes` 0), yet the checksum shows one slot differing in `xr` and `sm` (the row count `n` matches). Count-only verification would have passed: explain why you need hashes.
2. Stalled consumer: stop the target with `docker compose -f "$SHARDS" stop shard2` while writers continue for two minutes, then check on shard1
   `SELECT slot_name, active, wal_status, pg_size_pretty(pg_wal_lsn_diff(pg_current_wal_lsn(), restart_lsn)) AS retained FROM pg_replication_slots`.
   The inactive slot pins WAL and `retained` grows with write volume. Cap the damage: `psh 1 -c "ALTER SYSTEM SET max_slot_wal_keep_size = '64MB'" -c "SELECT pg_reload_conf()"`, run `psh 1 -c CHECKPOINT`, and observe `wal_status` go from `reserved` to `unreserved` and then `lost` (invalidation is performed by the checkpointer): the target now has to be rebuilt from a new snapshot.

**Reflection questions.**
1. Why is a log-based change stream safer than application dual writes for this job?
2. What would break if the writers also used a sequence on the target (id collisions), and how does the project's id scheme avoid it?
3. What does the epoch check at the router add that this lab did not have?

**Cleanup.** `docker compose -f "$SHARDS" down -v; rm -f /tmp/m05/slice0.csv /tmp/m05/*.sum`

---

## Lab 9: Redis Cluster slots, redirects and lost writes with and without WAIT

**Goal.** Understand slot ownership and `MOVED`, then show that a failover loses acknowledged writes under async
replication, and that `WAIT 1` identifies the writes that are safe.

**Prerequisites / setup.**

```sh
docker compose -f "$RC" up -d
until docker compose -f "$RC" exec -T rc1 redis-cli -p 7001 cluster info | grep -q cluster_state:ok; do sleep 1; done
rcli() { docker compose -f "$RC" exec -T rc1 redis-cli -p 7001 "$@"; }     # not cluster-aware
rcc()  { docker compose -f "$RC" exec -T rc1 redis-cli -c -p 7001 "$@"; }  # follows MOVED/ASK
```

Run clients inside the network: from the host, redirections point at internal addresses (see the header of the compose file).

**Tasks.**
1. Topology: `rcli cluster nodes` (record which node is primary for which slot range and who replicates whom) and `rcli cluster info`.
2. Redirects: `rcli CLUSTER KEYSLOT foo` (12182), then `rcli SET foo bar` without `-c` (expect a `MOVED` error if node 7001 does not own slot 12182), and `rcc SET foo bar` (follows the redirect).
3. Multi-key rules: `rcc MSET a 1 b 2` (expect `CROSSSLOT`), `rcc MSET '{u1}:a' 1 '{u1}:b' 2` (works: hash tag).
4. Acked writers. Plain writer, one key per call: `i=1; while [ $i -le 3000 ]; do rcc SET w:$i $i | grep -q OK && echo $i; i=$((i+1)); done > /tmp/m05/plain.acked &`. A `WAIT` writer: `printf 'SET v:%s %s\nWAIT 1 50\n' $i $i | rcc` (one connection per attempt, so `WAIT` covers that connection's last write) and ack only if the first reply is `OK` and the second is `1`.
5. Force the loss window: find the replica of the primary that owns many of your keys (use `cluster nodes`; say it is `rc2`'s replica, `rc5`). Freeze the replica: `docker pause sdm-rc5`. Run both writers for 10 s. Then kill the primary hard: `docker kill sdm-rc2`, then `docker unpause sdm-rc5`.
6. Wait for the failover (`rcli cluster nodes` shows the former replica as `master`; node timeout is 5 s in this compose file, so expect roughly 5-15 s). Read back: for each acked id check presence with `rcc GET w:<id>` (or scan each current primary: `docker compose -f "$RC" exec -T rcN redis-cli -p 700N --scan --pattern 'w:*'`).
7. Compute `lost_plain` (acked in `plain.acked` but absent) and `lost_wait` (acked by `WAIT` but absent). Also record how many `WAIT` writes returned `0` while the replica was frozen.

**What to measure.** keys acked, keys present after failover, `lost_plain`, `lost_wait`, failover duration (time from
kill to `cluster_state:ok` plus new master visible), number of `WAIT` replies equal to 0.

**Expected observations (hardware-dependent).**
* Slots split into 3 ranges: 0-5460, 5461-10922, 10923-16383 (5,461 + 5,462 + 5,461 = 16,384).
* `lost_plain`: all plain-acked writes to keys owned by `rc2` during the freeze are lost (roughly a third of keys written in
  those 10 s, because 3 primaries own thirds of the slots); keys written before the pause survive.
* `lost_wait`: 0. Writes whose `WAIT` returned 0 were never counted as acknowledged by the safer writer.
* Failover takes about `cluster-node-timeout` (5 s) plus election time; writes to the failed slot range fail with errors until then.
* Caveat for your write-up: `WAIT` narrows the window but is not a consensus guarantee; a replica that acknowledged can itself fail before promotion.

**Break it.** Freeze a primary instead of killing it, to see the stalled-leader shape: start the plain writer again, then
`docker pause sdm-rc3` for 20 s (long enough for the other primaries to declare it failed and promote its replica), then `docker unpause sdm-rc3`.
Writes to `rc3`'s slots fail or time out while it is frozen and until the promotion completes (about the node timeout plus election). After
the unpause, `rcli cluster nodes` shows the old primary rejoining as a replica of its former replica, discarding whatever it held beyond the
promoted node's history. Any write it accepted from clients that reached it just before the freeze and that had not replicated is gone: this is the
loss window in miniature, and its length is bounded by `cluster-node-timeout`.

**Reflection questions.**
1. Which acknowledged writes did a plain client lose and why does asynchronous replication make that unavoidable without `WAIT`?
2. What would you change in the key design so that a multi-key operation keeps working (hash tags), and what is the risk (a hot slot)?
3. Why does the cluster need an odd number (at least 3) of primaries?

**Cleanup.** `docker compose -f "$RC" down -v; rm -f /tmp/m05/plain.acked`

---

## Lab 10: Quorum arithmetic, simulated and on Cassandra

**Goal.** Predict stale-read probability and availability for W/R choices, check against `sdm sim replication`, and
observe Cassandra's tunable consistency (to the extent a single-node stack allows).

**Prerequisites / setup.** `docker compose -f "$CASS" up -d` (first start takes 60-90 s; wait for healthy:
`until docker compose -f "$CASS" exec -T cassandra cqlsh -e "describe keyspaces" >/dev/null 2>&1; do sleep 5; done`).
Compute the analytical table first, from the formula `P(stale at t=0) = C(N-W, R) / C(N, R)` for N = 3 and N = 5, every W and R from 1 to N.

**Tasks.**
1. Simulate the grid: `for w in 1 2 3; do for r in 1 2 3; do echo "N=3 W=$w R=$r"; sdm sim replication --replicas 3 --w $w --r $r --failure-rate 0.05 --duration 600s --seed 42; done; done`. Do the same for N=5 and `--failure-rate 0.2`.
2. Tabulate stale-read probability and availability from the output. Run `sdm sim replication --help` first and write down how the simulator defines `failure-rate` and staleness (in particular whether it models background propagation) so you compare like with like.
3. Single-node Cassandra, replication factor 3 (the node is the only replica that can exist):
   ```sh
   docker compose -f "$CASS" exec -T cassandra cqlsh <<'EOF'
   CREATE KEYSPACE IF NOT EXISTS shop WITH replication = {'class': 'SimpleStrategy', 'replication_factor': 3};
   CREATE TABLE IF NOT EXISTS shop.kv (k int PRIMARY KEY, v text);
   CONSISTENCY ONE;
   INSERT INTO shop.kv (k, v) VALUES (1, 'a');
   SELECT * FROM shop.kv WHERE k = 1;
   CONSISTENCY QUORUM;
   INSERT INTO shop.kv (k, v) VALUES (2, 'b');
   SELECT * FROM shop.kv WHERE k = 1;
   CONSISTENCY ALL;
   SELECT * FROM shop.kv WHERE k = 1;
   EOF
   ```
4. Switch to RF=1 (`ALTER KEYSPACE shop WITH replication = {'class': 'SimpleStrategy', 'replication_factor': 1}`) and repeat the three levels.
5. Query tracing at `ONE`: `TRACING ON; SELECT * FROM shop.kv WHERE k = 1;` and read which replicas were contacted.

**What to measure.** Simulated and analytic `P(stale)` for each (N, W, R); availability under failure; whether each
consistency level succeeded at RF=3 and RF=1.

**Expected observations.**
* Analytic: N=3: (W=1,R=1) 2/3; (W=2,R=1) 1/3; (W=1,R=2) 1/3; (W=2,R=2) 0; (W=3,R=1) 0. N=5: (2,2) 0.3; (1,1) 0.8; (2,3) 0.1; (3,3) 0.
  The simulator's numbers should match the shape: zero exactly when `W+R>N`, and availability falling as W and R rise.
* At RF=3 on a single node (the only node cannot satisfy two replicas), `ONE` should succeed and `QUORUM`/`ALL` should
  fail with an `Unavailable` error ("Cannot achieve consistency level ..."). At RF=1 every level succeeds. This is the
  real, observable face of "R and W count replicas, not nodes you wish you had". If your Cassandra version behaves
  differently, record the exact message and explain it.
* All three failing statements are fast (the coordinator knows the replica count before contacting anyone).

**Break it.** Raise the simulated failure rate to 0.4-0.5 for N=3 and compare (W=2,R=2) availability with (W=1,R=1):
quorum becomes the less available configuration. Write down the analytic availability of "at least W of N nodes up" for per-node
availability p = 0.9, 0.99 and compare to the simulator.

**Reflection questions.**
1. Why does `R + W > N` not give linearizability? List two concrete counter-examples from the lesson.
2. Which operations in an orders system would you run at `LOCAL_QUORUM`, which at `ONE`, which would need a lightweight transaction?
3. What do sloppy quorums and hinted handoff buy and cost?

**Cleanup.** `docker compose -f "$CASS" down -v`

---

## Lab 11: Write skew, snapshot isolation and serializable retries

**Goal.** Reproduce write skew under `REPEATABLE READ` (snapshot isolation in Postgres), then fix it with
`SERIALIZABLE` and a retry loop, and measure the retry cost.

**Prerequisites / setup.** `docker compose -f "$REPL" up -d primary` (replicas not needed). Open two interactive
sessions: `docker compose -f "$REPL" exec primary psql -U app -d app` (terminals A and B; no `-T` so they get a TTY).

```sql
CREATE TABLE doctors (id int PRIMARY KEY, pair int NOT NULL, on_call boolean NOT NULL);
INSERT INTO doctors SELECT g, g / 2, true FROM generate_series(0, 39) g;   -- pairs 0..19, doctor ids 2p and 2p+1
```

Invariant: every pair has at least one doctor on call.

**Tasks.**
1. Manual interleaving at `REPEATABLE READ`, on pair 1 (ids 2 and 3):
   * A: `BEGIN ISOLATION LEVEL REPEATABLE READ; SELECT count(*) FROM doctors WHERE pair = 1 AND on_call;` (2)
   * B: the same two statements (2)
   * A: `UPDATE doctors SET on_call = false WHERE id = 2; COMMIT;`
   * B: `UPDATE doctors SET on_call = false WHERE id = 3; COMMIT;` (both commit)
   * `SELECT * FROM doctors WHERE pair = 1;` shows the invariant broken.
2. Reset (`UPDATE doctors SET on_call = true`) and repeat with `ISOLATION LEVEL SERIALIZABLE`. The second `COMMIT` (or the second `UPDATE`) fails with
   `ERROR: could not serialize access due to read/write dependencies among transactions` (SQLSTATE 40001).
3. Automate: create the pgbench script inside the container (`docker compose -f "$REPL" exec -T primary sh -c 'cat > /tmp/skew.sql' <<'EOF' ... EOF`):
   ```sql
   \set p random(0, 19)
   \set id 2 * :p + random(0, 1)
   BEGIN ISOLATION LEVEL :iso;
   SELECT count(*) AS c FROM doctors WHERE pair = :p AND on_call \gset
   SELECT pg_sleep(0.005);
   \if :c >= 2
   UPDATE doctors SET on_call = false WHERE id = :id;
   \endif
   COMMIT;
   ```
   Each transaction reads its pair's on-call count and, if at least two are on call, takes one (randomly chosen) doctor off call. Run it at each level, 16 clients, 15 s:
   `docker compose -f "$REPL" exec -T primary pgbench -n -f /tmp/skew.sql -D iso="REPEATABLE READ" -c 16 -j 4 -T 15 -U app app`,
   then `-D iso="SERIALIZABLE"` (default `--max-tries=1`), then `-D iso="SERIALIZABLE" --max-tries=10`.
4. After each run count violated pairs: `SELECT count(*) FROM (SELECT pair FROM doctors GROUP BY pair HAVING count(*) FILTER (WHERE on_call) = 0) x` and reset the table.

**What to measure.** `violated_pairs`, pgbench `number of failed transactions` and (with `--max-tries=10`) `number of retried transactions` and tps.

**Expected observations.**
* Step 1: both commit; the pair ends with zero doctors on call (write skew).
* Step 2: exactly one of the two fails with SQLSTATE 40001; retrying it re-reads `count = 1` and correctly does nothing.
* Step 3-4: `repeatable read`: violated pairs typically 1-10 of 20 (nondeterministic; the 5 ms sleep widens the window; if you get 0, raise clients or lower pair count).
  `serializable`: violated pairs always 0, with a failed-transaction count in the hundreds with `--max-tries=1` and mostly retried (not failed) with `--max-tries=10`; tps lower by a modest factor.

**Break it.** Try a guard that looks plausible but does not help: lock only the row you will modify (`SELECT 1 FROM doctors WHERE id = :id FOR UPDATE` before the count) and show that skew still occurs at `REPEATABLE READ` (you locked your own row, not your partner's). Then lock the whole pair (`SELECT 1 FROM doctors WHERE pair = :p FOR UPDATE` as the first statement after `BEGIN`) and re-run: at `READ COMMITTED` the violation disappears with no failures (the waiting transaction re-reads after the lock is released), at `REPEATABLE READ` the violation also disappears but the waiter fails with a serialization error ("could not serialize access due to concurrent update") and must be retried. Explicit locking is the manual alternative to `SERIALIZABLE`: it works only if every code path takes the same lock.

**Reflection questions.**
1. Which statement-level property makes this anomaly impossible at `SERIALIZABLE` and what does the database track to detect it (rw-dependencies on predicates)?
2. Under sharding by `user_id`, which invariants of the orders system become unenforceable by the database, and which remain local?
3. Why must a `SERIALIZABLE` application have a retry loop in every code path that writes?

**Cleanup.** `docker compose -f "$REPL" down -v`

---

## Lab 12: MongoDB embedding versus referencing

**Goal.** Measure order-with-items reads and a growth anti-pattern in MongoDB, and tie the result to the access-pattern rule.

**Prerequisites / setup.** `docker compose -f "$MONGO" up -d`. Quick path: 200k orders, about 600k items. Full path: 5M orders (about 15M items; needs several GB of disk).

```sh
sdm gen orders --count 200k --seed 42 --users 20000 --format ndjson --out /tmp/m05/orders.ndjson
sdm gen order-items --orders 200k --products 5000 --items-per-order mean:3 --seed 42 --format ndjson --out /tmp/m05/items.ndjson
mg() { docker compose -f "$MONGO" exec -T mongo mongosh --quiet shop --eval "$1"; }
docker compose -f "$MONGO" exec -T mongo mongoimport --db shop --collection orders_ref --type json < /tmp/m05/orders.ndjson
docker compose -f "$MONGO" exec -T mongo mongoimport --db shop --collection items < /tmp/m05/items.ndjson
mg 'db.orders_ref.createIndex({id:1}); db.items.createIndex({order_id:1})'
mg 'db.orders_ref.aggregate([{$lookup:{from:"items",localField:"id",foreignField:"order_id",as:"items"}},{$out:"orders_emb"}])'
mg 'db.orders_emb.createIndex({id:1}); db.orders_emb.createIndex({user_id:1})'
```

**Tasks.**
1. Verify counts: `orders_ref`, `items`, `orders_emb` each have the expected number of documents, and `orders_emb` documents carry arrays of about 3 items (check `db.orders_emb.aggregate([{$group:{_id:null,avg:{$avg:{$size:"$items"}}}}])`).
2. Time three read strategies for "load order by id with its items", 5,000 random ids each, printing per-call milliseconds, then summarize with `sdm util histogram -`:
   ```sh
   mg 'const ids=[]; for(let i=0;i<5000;i++) ids.push(1+Math.floor(Math.random()*200000));
       for (const id of ids) { const t=process.hrtime.bigint();
         const o=db.orders_ref.findOne({id:id}); const it=db.items.find({order_id:id}).toArray();
         print(Number(process.hrtime.bigint()-t)/1e6); }' | sdm util histogram -
   ```
   Variants: (b) one `orders_emb.findOne({id:id})`; (c) `orders_ref.aggregate([{$match:{id:id}},{$lookup:{from:"items",localField:"id",foreignField:"order_id",as:"items"}}])`.
3. Update cost: increment `quantity` of one embedded line (`orders_emb.updateOne({id:id,"items.line_no":1},{$inc:{"items.$.quantity":1}})`) versus the referenced equivalent (`items.updateOne({order_id:id,line_no:1},{$inc:{quantity:1}})`), 5,000 ids each.
4. "Orders for a user" (`user_id`): with the embedded model, one query returns orders with items; with references, count the queries you need for 20 orders.
5. Storage: `mg 'printjson([db.orders_ref.stats().storageSize, db.items.stats().storageSize, db.orders_emb.stats().storageSize])'`.

**What to measure.** p50 and p99 of each read strategy (ms), update latency per model, round trips per use case, storage size per model.

**Expected observations (hardware-dependent).**
* Embedded single read p50 below the two-query version (roughly 0.3-1.5 ms versus 0.6-3 ms per order inside a container with
  `mongosh` overhead; the ratio is the robust part, expect embedded at about 40-70% of the two-query time); `$lookup` sits between them or close
  to two queries; all needing the `order_id` index, which you can prove by dropping it and watching `$lookup` degrade by orders of
  magnitude on the full path.
* Updates of one line: similar cost; the embedded document rewrites a slightly larger document.
* Storage: embedded smaller than two collections with an extra index by about 5-30%, because per-document overhead and the second index disappear.

**Break it.** Unbounded array anti-pattern: create `comments` embedded in a single "viral" order and keep pushing:
`mg 'for(let i=0;i<200;i++){ const batch=[]; for(let j=0;j<1000;j++) batch.push({u:j, body:"x".repeat(100)}); db.orders_emb.updateOne({id:1},{$push:{comments:{$each:batch}}}); }'`.
Expect the loop to fail with `MongoServerError: Resulting document after update is larger than 16777216` before 200 iterations (the
limit is 16 MB, so on the order of 100,000 such comments). Measure the update latency growth as the document grows (time batch 1 versus batch 100). Fix by moving
comments to their own collection with `{order_id, ts}` index and the subset pattern (embed the latest 10).

**Reflection questions.**
1. For which access patterns of the orders system would you embed items, and for which would you reference?
2. What breaks if a product's price changes and items embed the product title and price?
3. What do you give up (relative to Postgres) when the order and its customer are separate documents with no foreign keys?

**Cleanup.** `docker compose -f "$MONGO" down -v; rm -f /tmp/m05/orders.ndjson /tmp/m05/items.ndjson`

---

## Tool requests

Capabilities that would make these labs and the project easier, listed instead of invented. None is used above.

* `sdm load http`: capture and persist selected response fields (for example a JSON field such as `id`) of every 2xx response to a file, so a write ledger can be built from the load generator instead of from the system under test. Today the labs and project require the system under test to log acknowledgements.
* `sdm load http`: per-line method and body in `--path-file` (for example `POST /orders {json}`), or body templating with a counter, so write load with unique bodies does not have to be encoded in query strings.
* `sdm util checksum`: a `--columns` option and a `--group-by-column N` option to print one checksum per key (slot) from a CSV, so per-slot verification can be done on exported files and not only in SQL. Also an option to emit a second hash (a sum) alongside the XOR.
* `sdm proxy`: a way to apply faults only in one direction (client to upstream, or upstream to client), to separate WAL-send and acknowledgement latency in Lab 3.
* `sdm sim replication`: document (in `--help`) the exact failure model and an output field for observed stale-read probability at time zero, to compare directly with `C(N-W,R)/C(N,R)`.
* `sdm gen orders`: an `--emails` or a `gen users` join option to generate orders and users sharing a consistent user-id range with unique emails (the project builds users and orders from two commands and relies on the `--users` flag matching).
* Infra: a 3-node Cassandra compose file (`cassandra-cluster.yml`) so Lab 10 can show real hinted handoff and `QUORUM` with a node down; a Debezium plus `kafka.yml` CDC lab; a `postgres-shards.yml` variant with `wal_level=logical` preconfigured (Lab 8 restarts the containers to enable it); and two more shard instances (`shard5`, `shard6` on 5505, 5506) for the 4-to-6 resharding project.

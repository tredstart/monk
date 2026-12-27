#!/usr/bin/env bash
export FUZZ_RUN=1 FUZZ_SHARDS=$(nproc)
rm -f fuzz-*.log
cargo test --release --test fuzz --no-run || exit 1

for seed in 1 2 3; do
  for k in $(seq 0 $((FUZZ_SHARDS - 1))); do echo "$seed $k"; done
done | xargs -P "$FUZZ_SHARDS" -n 2 sh -c '
  FUZZ_SEED=$0 FUZZ_SHARD=$1 cargo test --release --test fuzz -- --ignored --nocapture > "fuzz-$0-$1.log" 2>&1 || echo "FAILED: seed $0 shard $1"'

grep -h "^seed" fuzz-*.log | awk '{a[$2]+=$5; u[$2]+=$7}
  END {for (s in a) print "seed", s, a[s], "accepted,", u[s], "unsound"}'

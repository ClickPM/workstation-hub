. /d/target/e2-scratch/e5-lib.sh
log "== P4 expiry: pair, never submit"
A=$(newpin); pair_bg p4 10.0.0.2 "$A" portable
for i in $(seq 0 11); do sleep 30; macapi list; done
log "-- late submit after expiry window"
submit "$A" 5
mllog p4 6
log "== P4 end"

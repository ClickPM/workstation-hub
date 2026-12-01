ML="$LOCALAPPDATA/Programs/Moonlight/6.2.0"
O=/d/target/e2-scratch/e5.txt
ts() { date +%H:%M:%S.%3N; }
log() { echo "$(ts) $*" | tee -a "$O"; }
newpin() { printf "%04d" $(( $(od -An -N2 -tu2 /dev/urandom) % 10000 )); }
# pair_bg <tag> <host> <pin> <identity: portable|registry>
pair_bg() {
  local dir="$ML"; [ "$4" = registry ] && dir=/d/target/e2-scratch
  ( cd "$dir" && "$ML/Moonlight.exe" pair "$2" --pin "$3" > "/d/target/e2-scratch/e5-$1.log" 2>&1; echo "$(ts) moonlight[$1] exit=$?" >> "$O" ) &
  log "moonlight[$1] pair $2 identity=$4 started"
}
submit() { echo "$1" | ssh mac python3 /tmp/e5_pin.py submit --match roth --as ROG --timeout "${2:-30}" 2>&1 | tee -a "$O"; }
macapi() { ssh mac python3 /tmp/e5_pin.py "$@" 2>&1 | tee -a "$O"; }
mllog() { grep -a -v -E "Executing request|FFmpeg|gamepad|mapping|QML|SDL Info|WoL" "/d/target/e2-scratch/e5-$1.log" | grep -a -i -E "pair|pin|error|critical|fail|cancel|expired|success" | sed -E 's/--pin [0-9]{4}/--pin ****/' | cut -c1-200 | tail -${2:-8}; }

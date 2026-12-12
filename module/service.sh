#!/system/bin/sh
MODDIR=${0%/*}
chmod 0755 "$MODDIR/chgctl" "$MODDIR/service.sh" || exit 1
chcon u:object_r:system_file:s0 "$MODDIR/chgctl" || echo 'chgctl: chcon failed' >&2

# Rust supervisor owns a kernel flock, reaps children and backs off 15..300s.
# The service also has its own singleton lock; an existing KO is never reloaded.
exec "$MODDIR/chgctl" supervise

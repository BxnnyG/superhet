# 42. The device daemon outlives its sample stream

## Status

Accepted

## Context

An unplugged stick, a USB error or an ended source closed the sample stream for good: the DSP
thread exited, the daemon stayed up, answered `/healthz` and still counted as online. With no
stick at start-up the daemon exited and compose restarted it in a loop.

## Decision

- `superhet-sdrd` keeps running without samples. The DSP thread owns the device; when the stream
  closes, or no block arrives for 3 s, it closes the device and reopens it with a backoff from
  0.5 s doubling to 10 s. It counts as recovered with the first block, not with a successful open.
- Everything built on the device uses one control handle that survives reopening. It remembers
  tuning, gain, ppm and bias tee, accepts changes during an outage and applies them to the next
  device. VFOs, plugin taps and claims are untouched.
- A missing or busy device at start-up is such an outage too. Only a specification that can never
  work (unknown scheme, bad parameter, no RTL-SDR support in the build) still ends the process.
- The outage is visible: `signal` in the state document and the device list (additive),
  `/readyz` 503, `superhet_sdrd_signal_present` and related metrics.
- `/healthz` stays liveness (it fails only if the DSP thread died) and remains what the compose
  health check asks. A health check on `/readyz` would mark the container unhealthy whenever no
  stick is plugged in: tools that restart unhealthy containers would loop, and the updater, which
  waits for healthy services, would report a failed update.

## Consequences

- A tune request during an outage succeeds although no hardware was touched; a value the hardware
  later refuses is logged and skipped.
- librtlsdr can fail to leave its read call after a USB error. The thread is then abandoned with
  its handle, which leaks that handle until the process ends.
- The daemon no longer signals a broken device by exiting; monitoring has to look at `/readyz` or
  the metrics.

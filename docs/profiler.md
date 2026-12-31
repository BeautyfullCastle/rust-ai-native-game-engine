# Profiler

Shows how long each simulation system takes in a play session. The command `orr profile`, the
editor's Profiler tab and the ERP method `sim.profile` read the same numbers.

## What is measured

- The host takes wall-clock time around each system, in schedule order. A system's time includes
  applying the commands it queued.
- The tick is the whole `Simulation::step`: the debug edits of the tick and all systems. Recording,
  checksums and snapshots that the play session does after the step are not included.
- Every step of the play session counts: ticks run by the clock, `sim.step`, replay playback and
  the ticks that a seek runs again. Verification runs use their own simulations and do not count.
- The host keeps the last 120 ticks. Each row has the last, average, 95th percentile (nearest rank)
  and maximum time in microseconds. Share is the system's average divided by the average tick.
  Shares add up to less than 100 percent because the tick has some work outside the systems.
- System names come from `System::name()`. The macro `fn_systems![move_player, collect_coins]` gives each
  system the name of its function. With the function `fn_systems([..])` all of them report the function
  type. Rows keep their schedule position, so they stay separate.

Profiling is off until a client switches it on, and it stays on until a client switches it off or
the host exits. Switching it on clears the old samples. Switching it off keeps them readable.
When it is off the simulation checks one empty option per system and reads no clock. The observer
cannot see or change the frame, so checksums are the same with profiling on and off.

```mermaid
flowchart LR
    step[Simulation::step] -- StepObserver --> host[ERP host: clock and 120 tick window]
    host -- sim.profile --> cli[orr profile]
    host -- sim.profile --> tab[Editor Profiler tab]
```

## Command line

```sh
orr sim start
orr sim play          # or: orr sim step 120
orr profile           # switches profiling on, waits for ticks, prints the table
orr profile --ticks 30
orr profile --json
orr profile --off
```

The table is sorted by average time. While the session runs, the command waits until the host holds
the wanted number of ticks (default 120), with a time limit. With no measured tick it prints what to
do next.

## Editor

Open the **Profiler** tab in the bottom panel and tick **Profile systems**. The tab shows the systems
sorted by average time with their share of the tick, a graph of recent tick times with the budget
line (one second divided by the session's tick rate), and the editor's own latencies (UI frame,
pump, requests, snapshot read). The tab asks the host a few times a second while it is visible and
profiling is on. It does not wait for the answer.

## ERP

`sim.profile` needs the `read` capability. `enable` (optional bool) switches measuring on or off.
The result is `{ enabled, ticks, tick, systems, recent_tick_us }`, with `systems` in schedule order.
`rpc.discover` lists the fields. Calls are not recorded in the activity log. A relay client host
(`orr_remote_host --join`) does not offer it.

## Not measured

- GPU time and rendering.
- The game window of `orr_app` in this report. `--times` of the game shows its pictures, views, drawing
  and rules, also without an ERP host and in a network game
  ([getting-started.md](getting-started.md#느린-곳-찾기), Korean).
- Simulations of the multiplayer session layer outside a play session.
- Time inside a system (there are no nested scopes).

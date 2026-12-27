import { cn } from "../ui";
import { formatDuration, stopsReception } from "./model";
import type { HealthSnapshot } from "./monitor";

/** The one message about an outage: cause, duration, what happens next. It goes by itself. */
export function OutageBanner({ health }: { health: HealthSnapshot }) {
  const { problem, since, now } = health;
  if (problem === null) return null;
  return (
    <div
      role="alert"
      data-testid="outage-banner"
      data-cause={problem.cause}
      className={cn(
        "shrink-0 border-b border-border px-4 py-2 text-sm",
        stopsReception(problem.cause) ? "bg-danger-soft text-danger" : "bg-warn-soft text-warn",
      )}
    >
      <span className="font-medium">{problem.title}</span>
      <span className="num"> · for {formatDuration(now - since)}</span>
      {/* Attempts and errors change every few seconds; only the headline is announced. */}
      <span aria-live="off" className="block text-xs">
        {problem.detail}
      </span>
    </div>
  );
}

/** Name and value pairs; rows without a value are left out. */
export function Facts({ rows }: { rows: [string, string | null | undefined][] }) {
  return (
    <dl className="grid grid-cols-[minmax(0,7.5rem)_minmax(0,1fr)] gap-x-3 gap-y-0.5">
      {rows.map(([name, value], i) =>
        value == null || value === "" ? null : (
          <div key={`${name}-${i}`} className="contents">
            <dt className="text-fg-subtle">{name}</dt>
            <dd className="num break-words text-fg">{value}</dd>
          </div>
        ),
      )}
    </dl>
  );
}

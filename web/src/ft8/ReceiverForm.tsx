import { useState, type FormEvent } from "react";
import { parseReceiver, type ReceiverText } from "../adsb/receiver";
import { Button, TextField } from "../ui";

/** Ask for the receiver position, kept in this browser only. */
export function ReceiverForm({ onSave }: { onSave: (text: ReceiverText) => void }) {
  const [open, setOpen] = useState(false);
  const [text, setText] = useState({ lat: "", lon: "" });
  const [error, setError] = useState<string | null>(null);
  if (!open) {
    return (
      <Button size="sm" variant="secondary" onClick={() => setOpen(true)}>
        Set my position for distances
      </Button>
    );
  }
  const submit = (e: FormEvent) => {
    e.preventDefault();
    const parsed = parseReceiver(text);
    setError(parsed.error);
    if (parsed.receiver !== null) onSave(text);
  };
  return (
    <form onSubmit={submit} className="flex flex-wrap items-end gap-2">
      <TextField
        label="Latitude"
        value={text.lat}
        onChange={(e) => setText({ ...text, lat: e.target.value })}
        error={error}
        className="w-32"
      />
      <TextField
        label="Longitude"
        value={text.lon}
        onChange={(e) => setText({ ...text, lon: e.target.value })}
        className="w-32"
      />
      <Button size="sm" type="submit">
        Save
      </Button>
    </form>
  );
}

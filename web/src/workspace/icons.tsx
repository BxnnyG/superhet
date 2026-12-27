// Inline icons of the window buttons.

function Icon({ d }: { d: string }) {
  return (
    <svg
      viewBox="0 0 24 24"
      width={14}
      height={14}
      fill="none"
      stroke="currentColor"
      strokeWidth={2}
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      <path d={d} />
    </svg>
  );
}

export const DockIcon = () => <Icon d="M4 5h16v14H4zM4 14h16" />;
export const FloatIcon = () => <Icon d="M9 9h11v11H9zM15 5V4H4v11h1" />;
export const WindowIcon = () => <Icon d="M14 4h6v6M20 4l-9 9M11 6H4v14h14v-7" />;
export const MoreIcon = () => (
  <svg viewBox="0 0 24 24" width={16} height={16} fill="currentColor" aria-hidden="true">
    <circle cx="5" cy="12" r="2" />
    <circle cx="12" cy="12" r="2" />
    <circle cx="19" cy="12" r="2" />
  </svg>
);

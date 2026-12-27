// The workspace: panels that dock, float or get their own window (docs/ui-design.md, ADR-0043).

export {
  workspace,
  usePanel,
  usePanelCompact,
  usePanelStatus,
  useWorkspace,
  WorkspaceContext,
} from "./context";
export { DockArea } from "./DockArea";
export { PanelControls } from "./PanelControls";
export { WorkspacePanel, type WorkspacePanelProps } from "./WorkspacePanel";
export { WorkspaceStore } from "./store";
export { PRESETS, PRESET_LABEL, type Preset } from "./persist";

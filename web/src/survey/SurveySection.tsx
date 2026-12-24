import { useCallback, useMemo, useState } from "react";
import { Card, LoadState, SectionHeader } from "../admin/common";
import { useLoad } from "../admin/useLoad";
import { createBookmarkApi, type BookmarkApi } from "../bookmarks/api";
import { createDeviceListApi, type DeviceListApi } from "../devices/api";
import { describeHttpError } from "../http";
import { createPluginApi, type PluginApi } from "../plugins/api";
import { navigate } from "../router";
import { Alert, Button, ConfirmDialog, Select, toasts } from "../ui";
import { createVfoApi, type VfoApi } from "../vfo/api";
import { ChangesCard } from "./ChangesCard";
import { ChannelsCard, type ChannelActions } from "./ChannelsCard";
import { HeatmapCard } from "./HeatmapCard";
import { SettingsCard } from "./SettingsCard";
import { StatusCard } from "./StatusCard";
import { createSurveyApi, type SurveyApi, type SurveyChannel } from "./api";
import { addChannel, createScannerList } from "./bookmarks";
import { vfoModeOf } from "./model";

interface Props {
  api?: SurveyApi;
  deviceApi?: DeviceListApi;
  vfoApi?: VfoApi;
  pluginApi?: PluginApi;
  bookmarkApi?: BookmarkApi;
}

/** Admin section "Band survey" (docs/band-survey.md): sweep status, settings, heat map, channels. */
export function SurveySection({ api: injected, deviceApi, vfoApi, pluginApi, bookmarkApi }: Props) {
  const api = useMemo(() => injected ?? createSurveyApi(), [injected]);
  const devices = useMemo(() => deviceApi ?? createDeviceListApi(), [deviceApi]);
  const vfos = useMemo(() => vfoApi ?? createVfoApi(), [vfoApi]);
  const plugins = useMemo(() => pluginApi ?? createPluginApi(), [pluginApi]);
  const bookmarks = useMemo(() => bookmarkApi ?? createBookmarkApi(), [bookmarkApi]);

  const list = useLoad(useCallback((signal: AbortSignal) => devices.list(signal), [devices]));
  const [chosen, setChosen] = useState<string | null>(null);
  const device = chosen ?? list.data?.find((d) => d.online)?.id ?? list.data?.[0]?.id ?? null;

  return (
    <div>
      <SectionHeader
        title="Band survey"
        description="Sweeps the whole tuning range of a device, finds where something transmits, guesses the service and keeps a long-term activity map. It only runs while nobody uses the device."
        actions={
          list.data && list.data.length > 1 ? (
            <Select
              aria-label="Device"
              options={list.data.map((d) => ({ value: d.id, label: d.label ?? d.id }))}
              value={device ?? ""}
              onChange={setChosen}
            />
          ) : undefined
        }
      />
      <LoadState loading={list.loading && !list.data} error={list.error} onRetry={list.reload} />
      {list.data && device === null && (
        <Alert tone="info">No device is known yet. Start a device daemon first.</Alert>
      )}
      {device !== null && (
        <DeviceSurvey
          key={device}
          api={api}
          device={device}
          vfos={vfos}
          plugins={plugins}
          bookmarks={bookmarks}
        />
      )}
    </div>
  );
}

function DeviceSurvey({
  api,
  device,
  vfos,
  plugins,
  bookmarks,
}: {
  api: SurveyApi;
  device: string;
  vfos: VfoApi;
  plugins: PluginApi;
  bookmarks: BookmarkApi;
}) {
  const load = useCallback((signal: AbortSignal) => api.overview(device, signal), [api, device]);
  const overview = useLoad(load, 5_000);
  const [busy, setBusy] = useState(false);
  const [confirmClear, setConfirmClear] = useState(false);
  const data = overview.data;
  const refreshKey = data?.status?.hop?.index ?? 0;

  const run = async (what: string, fn: () => Promise<unknown>) => {
    setBusy(true);
    try {
      await fn();
      overview.reload();
    } catch (e) {
      toasts.push({ tone: "danger", title: what, body: describeHttpError(e) });
    } finally {
      setBusy(false);
    }
  };

  const actions: ChannelActions = useMemo(() => {
    const tuneVfo = async (c: SurveyChannel) => {
      const mode = vfoModeOf(c.suggest.mode);
      if (mode === null) throw new Error("This service cannot be listened to directly.");
      return vfos.create(device, {
        freqHz: c.freqHz,
        mode,
        bandwidthHz: c.suggest.bandwidthHz ?? undefined,
      });
    };
    return {
      async tune(c) {
        await tuneVfo(c);
        navigate(`/?dev=${encodeURIComponent(device)}`);
      },
      async decode(c) {
        const pluginId = c.suggest.pluginId;
        if (pluginId === null) throw new Error("No first-party decoder for this service.");
        if (vfoModeOf(c.suggest.mode) === null) {
          // Wideband services (ADS-B, DAB, TETRA) take the device themselves.
          await plugins.start({ pluginId, device, freqHz: c.freqHz });
        } else {
          const reply = await tuneVfo(c);
          await plugins.start({ pluginId, device, vfo: reply.vfo.id });
        }
        navigate(`/?dev=${encodeURIComponent(device)}`);
      },
      bookmark: (c, scan) => addChannel(bookmarks, c, scan),
      scannerList: (query, name) => createScannerList(api, bookmarks, device, query, name),
    };
  }, [api, device, vfos, plugins, bookmarks]);

  if (!data)
    return (
      <LoadState loading={overview.loading} error={overview.error} onRetry={overview.reload} />
    );
  return (
    <div className="grid gap-5">
      {overview.error && <Alert>{overview.error}</Alert>}
      <StatusCard
        api={api}
        device={device}
        status={data.status}
        online={data.status !== null}
        busy={busy}
        onStart={() => void run("Starting the survey failed", () => api.start(device))}
        onStop={() => void run("Stopping the survey failed", () => api.stop(device))}
      />
      <HeatmapCard api={api} device={device} />
      <ChangesCard api={api} device={device} status={data.status} />
      <ChannelsCard api={api} device={device} actions={actions} refreshKey={refreshKey} />
      <SettingsCard
        key={JSON.stringify(data.settings)}
        settings={data.settings}
        saving={busy}
        onSave={(s) => void run("Saving the settings failed", () => api.saveSettings(device, s))}
      />
      <Card title="Data" description={`${data.channels} channels stored for this device.`}>
        <div className="flex flex-wrap items-center justify-between gap-3 p-4">
          <p className="max-w-xl text-sm text-fg-muted">
            The heat map is pruned after SUPERHET_SURVEY_RETENTION_DAYS (default 30); the channel
            map is kept until you clear it.
          </p>
          <Button variant="danger" onClick={() => setConfirmClear(true)}>
            Clear survey data
          </Button>
        </div>
      </Card>
      {confirmClear && (
        <ConfirmDialog
          title="Clear all survey data?"
          confirmLabel="Clear"
          confirmVariant="danger"
          busy={busy}
          onCancel={() => setConfirmClear(false)}
          onConfirm={() => {
            setConfirmClear(false);
            void run("Clearing failed", () => api.clear(device));
          }}
        >
          Channels, hop statistics and the heat map of {device} are deleted. Settings stay.
        </ConfirmDialog>
      )}
    </div>
  );
}

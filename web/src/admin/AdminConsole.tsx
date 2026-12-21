import {
  useEffect,
  useMemo,
  useState,
  type ComponentType,
  type MouseEvent,
  type ReactNode,
} from "react";
import { useAuth } from "../auth/context";
import { navigate } from "../router";
import { PHONE_QUERY, useMediaQuery } from "../shell/useMediaQuery";
import {
  ActivityIcon,
  ArchiveIcon,
  SignalIcon,
  ArrowLeftIcon,
  Badge,
  BanIcon,
  BellIcon,
  Button,
  DownloadIcon,
  ChevronDownIcon,
  GlobeIcon,
  LinkIcon,
  IconButton,
  KeyIcon,
  ListIcon,
  LockIcon,
  Logo,
  PlainButton,
  MonitorIcon,
  PlaneIcon,
  PlugIcon,
  SearchIcon,
  LogOutIcon,
  ShieldIcon,
  SlidersIcon,
  Toaster,
  UsersIcon,
  cn,
} from "../ui";
import { createAdsbApi, type AdsbApi } from "../adsb/api";
import { createDeviceListApi, type DeviceListApi } from "../devices/api";
import { createPluginApi, type PluginApi } from "../plugins/api";
import { createAdminApi, type AdminApi } from "./api";
import { createHistoryApi, type HistoryApi } from "./historyApi";
import { DecoderHistorySection } from "./DecoderHistorySection";
import { AircraftDbSection } from "./AircraftDbSection";
import { AuditSection } from "./AuditSection";
import { AuditSettingsSection } from "./AuditSettingsSection";
import { BackupSection } from "./BackupSection";
import { BansSection } from "./BansSection";
import { ClientReportSection } from "./ClientReportSection";
import { DevicePoliciesSection } from "./DevicePoliciesSection";
import { GuestSection } from "./GuestSection";
import { LimitsSection } from "./LimitsSection";
import { NotificationsSection } from "./NotificationsSection";
import { OidcSection } from "./OidcSection";
import { PluginsSection } from "./PluginsSection";
import { SessionsSection } from "./SessionsSection";
import { ShareLinksSection } from "./ShareLinksSection";
import { UpdatesSection } from "./UpdatesSection";
import { useAvailableUpdate } from "../shell/useVersion";
import { UsersSection } from "./UsersSection";
import { SurveySection } from "../survey/SurveySection";

interface NavItem {
  id: string;
  label: string;
  Icon: ComponentType<{ size?: number; className?: string }>;
}

export const ADMIN_SECTIONS: readonly NavItem[] = [
  { id: "users", label: "Users and invites", Icon: UsersIcon },
  { id: "sessions", label: "Live sessions", Icon: ActivityIcon },
  { id: "audit", label: "Audit log", Icon: ListIcon },
  { id: "bans", label: "Address bans", Icon: BanIcon },
  { id: "devices", label: "Device access", Icon: LockIcon },
  { id: "plugins", label: "Plugins", Icon: PlugIcon },
  { id: "survey", label: "Band survey", Icon: SignalIcon },
  { id: "decoder-history", label: "Decoder history", Icon: SearchIcon },
  { id: "adsb-data", label: "ADS-B data", Icon: PlaneIcon },
  { id: "notifications", label: "Notifications", Icon: BellIcon },
  { id: "guests", label: "Guest access", Icon: GlobeIcon },
  { id: "share", label: "Share links", Icon: LinkIcon },
  { id: "sso", label: "Single sign-on", Icon: KeyIcon },
  { id: "client-info", label: "Client device info", Icon: MonitorIcon },
  { id: "audit-settings", label: "Audit settings", Icon: ShieldIcon },
  { id: "limits", label: "Limits", Icon: SlidersIcon },
  { id: "backup", label: "Backup", Icon: ArchiveIcon },
  { id: "updates", label: "About and updates", Icon: DownloadIcon },
];

export function sectionPath(id: string): string {
  return `/admin/${id}`;
}

/** The section for a path segment; the first section for "" and unknown names. */
export function resolveSection(segment: string): NavItem {
  return ADMIN_SECTIONS.find((s) => s.id === segment) ?? (ADMIN_SECTIONS[0] as NavItem);
}

interface Props {
  /** Path segment after `/admin/`; "" shows the first section. */
  section: string;
  api?: AdminApi;
  pluginApi?: PluginApi;
  adsbApi?: AdsbApi;
  deviceApi?: DeviceListApi;
  historyApi?: HistoryApi;
}

/**
 * Admin console at `/admin`: a sidebar of sections (a scrolling tab strip on narrow screens) and
 * the section body. Only admins get here; the server enforces it on every call regardless.
 */
export default function AdminConsole({
  section,
  api: injected,
  pluginApi: injectedPlugins,
  adsbApi: injectedAdsb,
  deviceApi: injectedDevices,
  historyApi: injectedHistory,
}: Props) {
  const api = useMemo(() => injected ?? createAdminApi(), [injected]);
  const pluginApi = useMemo(() => injectedPlugins ?? createPluginApi(), [injectedPlugins]);
  const adsbApi = useMemo(() => injectedAdsb ?? createAdsbApi(), [injectedAdsb]);
  const deviceApi = useMemo(() => injectedDevices ?? createDeviceListApi(), [injectedDevices]);
  const historyApi = useMemo(() => injectedHistory ?? createHistoryApi(), [injectedHistory]);
  const auth = useAuth();
  const updateAvailable = useAvailableUpdate(true) !== null;
  const current = resolveSection(section);
  // Phones: the 15 sections are a list behind one button naming the current one.
  const phone = !useMediaQuery(PHONE_QUERY);
  const [navOpen, setNavOpen] = useState(false);
  // `/admin` and unknown sections canonicalise to the first section's path.
  useEffect(() => {
    if (section !== current.id) navigate(sectionPath(current.id), { replace: true });
  }, [section, current.id]);

  return (
    <div className="flex h-full flex-col overflow-hidden bg-surface-0 text-fg">
      <header className="flex h-[calc(3rem+env(safe-area-inset-top))] shrink-0 items-center gap-3 border-b border-border bg-surface-1 px-3 pt-[env(safe-area-inset-top)] shell:px-4">
        <Logo />
        <Badge tone="accent">Admin</Badge>
        <div className="flex-1" />
        <Button
          variant="secondary"
          icon={<ArrowLeftIcon size={14} />}
          onClick={() => navigate("/")}
          className="max-phone:h-11"
        >
          <span className="max-phone:sr-only">Back to receiver</span>
        </Button>
        {auth && (
          <>
            <span className="max-shell:hidden text-sm text-fg-muted" data-testid="admin-user">
              {auth.username}
            </span>
            <IconButton
              label="Sign out"
              tooltipAlign="end"
              className="max-phone:size-11"
              onClick={() => void auth.signOut()}
            >
              <LogOutIcon />
            </IconButton>
          </>
        )}
      </header>

      <div className="flex min-h-0 flex-1 flex-col shell:flex-row">
        <nav
          aria-label="Admin sections"
          className={cn(
            "shrink-0 border-b border-border bg-surface-1",
            "shell:w-60 shell:overflow-y-auto shell:border-r shell:border-b-0 shell:p-3",
          )}
        >
          {phone && (
            <PlainButton
              aria-expanded={navOpen}
              aria-controls="admin-sections"
              onClick={() => setNavOpen((o) => !o)}
              className="flex h-12 w-full items-center gap-2.5 px-4 text-left text-sm font-semibold"
            >
              <current.Icon size={16} className="shrink-0 text-fg-muted" />
              <span className="min-w-0 flex-1 truncate">{current.label}</span>
              <ChevronDownIcon
                size={16}
                className={cn(
                  "shrink-0 text-fg-muted transition-transform",
                  navOpen && "rotate-180",
                )}
              />
            </PlainButton>
          )}
          <ul
            id="admin-sections"
            className={cn(
              "flex gap-1 overflow-x-auto px-2 py-2 shell:flex-col shell:overflow-visible shell:p-0",
              // Phones: a list below the button, scrolling on its own when it is long.
              phone &&
                "max-h-[55dvh] flex-col overflow-x-hidden overflow-y-auto overscroll-contain",
              phone && !navOpen && "hidden",
            )}
          >
            {ADMIN_SECTIONS.map(({ id, label, Icon }) => {
              const active = id === current.id;
              return (
                <li key={id} className="shrink-0">
                  <NavLink href={sectionPath(id)} active={active} onGo={() => setNavOpen(false)}>
                    <Icon size={16} className="shrink-0" />
                    <span>{label}</span>
                    {id === "updates" && updateAvailable && (
                      <Badge tone="accent" className="ml-auto">
                        Update
                      </Badge>
                    )}
                  </NavLink>
                </li>
              );
            })}
          </ul>
        </nav>
        <main className="min-h-0 min-w-0 flex-1 overflow-y-auto" aria-label={current.label}>
          <div className="mx-auto w-full max-w-5xl px-4 py-6 shell:px-8">
            <SectionBody
              id={current.id}
              api={api}
              pluginApi={pluginApi}
              adsbApi={adsbApi}
              deviceApi={deviceApi}
              historyApi={historyApi}
              selfId={auth?.userId ?? null}
            />
          </div>
        </main>
      </div>
      <Toaster />
    </div>
  );
}

function NavLink({
  href,
  active,
  onGo,
  children,
}: {
  href: string;
  active: boolean;
  /** After a click that navigates inside the app. */
  onGo: () => void;
  children: ReactNode;
}) {
  const go = (e: MouseEvent<HTMLAnchorElement>) => {
    // Let the browser handle new-tab clicks; everything else stays in the single page app.
    if (e.metaKey || e.ctrlKey || e.shiftKey || e.button !== 0) return;
    e.preventDefault();
    navigate(href);
    onGo();
  };
  return (
    <a
      href={href}
      onClick={go}
      aria-current={active ? "page" : undefined}
      className={cn(
        "focus-ring flex h-9 items-center gap-2.5 rounded-md px-2.5 text-sm font-medium whitespace-nowrap",
        "transition-colors duration-150 max-phone:h-11",
        active ? "bg-accent-soft text-fg" : "text-fg-muted hover:bg-surface-2 hover:text-fg",
      )}
    >
      {children}
    </a>
  );
}

function SectionBody({
  id,
  api,
  pluginApi,
  adsbApi,
  deviceApi,
  historyApi,
  selfId,
}: {
  id: string;
  api: AdminApi;
  pluginApi: PluginApi;
  adsbApi: AdsbApi;
  deviceApi: DeviceListApi;
  historyApi: HistoryApi;
  selfId: number | null;
}) {
  switch (id) {
    case "users":
      return <UsersSection api={api} selfId={selfId} />;
    case "sessions":
      return <SessionsSection api={api} />;
    case "audit":
      return <AuditSection api={api} />;
    case "bans":
      return <BansSection api={api} />;
    case "devices":
      return <DevicePoliciesSection api={api} deviceApi={deviceApi} />;
    case "plugins":
      return <PluginsSection api={pluginApi} />;
    case "decoder-history":
      return <DecoderHistorySection api={historyApi} />;
    case "adsb-data":
      return <AircraftDbSection api={adsbApi} />;
    case "notifications":
      return <NotificationsSection />;
    case "share":
      return <ShareLinksSection api={api} deviceApi={deviceApi} />;
    case "guests":
      return <GuestSection api={api} />;
    case "sso":
      return <OidcSection api={api} />;
    case "client-info":
      return <ClientReportSection api={api} />;
    case "audit-settings":
      return <AuditSettingsSection api={api} />;
    case "limits":
      return <LimitsSection api={api} />;
    case "backup":
      return <BackupSection />;
    case "updates":
      return <UpdatesSection />;
    case "survey":
      return <SurveySection deviceApi={deviceApi} />;
    default:
      return null;
  }
}

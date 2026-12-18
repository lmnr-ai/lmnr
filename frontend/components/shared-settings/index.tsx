"use client";

import {
  Activity,
  Bell,
  Cloud,
  Code2,
  CreditCard,
  DollarSign,
  FileBarChart,
  Key,
  KeyRound,
  ScrollText,
  Settings2,
  ShieldCheck,
  Sparkles,
  Unplug,
  Users,
} from "lucide-react";
import { useSearchParams } from "next/navigation";
import { useMemo } from "react";

import UpgradeNotice from "@/components/common/upgrade-notice";
import AlertsSettings from "@/components/settings/alerts";
import CustomModelCosts from "@/components/settings/custom-model-costs";
import DeleteProject from "@/components/settings/delete-project";
import PiiRedaction from "@/components/settings/pii-redaction";
import ProjectApiKeys from "@/components/settings/project-api-keys";
import RenameProject from "@/components/settings/rename-project";
import RenderTemplates from "@/components/settings/render-templates";
import { SettingsSectionHeader } from "@/components/settings/settings-section";
import { ThemeToggle } from "@/components/theme/theme-toggle";
import Header from "@/components/ui/header";
import { ScrollArea } from "@/components/ui/scroll-area";
import {
  Sidebar,
  SidebarContent,
  SidebarGroup,
  SidebarMenu,
  SidebarProvider,
  SidebarSectionLabel,
} from "@/components/ui/sidebar";
import AuditLog from "@/components/workspace/audit-log";
import WorkspaceBilling from "@/components/workspace/billing";
import WorkspaceDeployment from "@/components/workspace/deployment-settings/workspace-deployment.tsx";
import WorkspaceLicense from "@/components/workspace/license";
import LlmProfiles from "@/components/workspace/llm-profiles";
import WorkspaceReports from "@/components/workspace/reports";
import WorkspaceUsage from "@/components/workspace/usage";
import WorkspaceIntegrations from "@/components/workspace/workspace-integrations";
import WorkspaceSettings from "@/components/workspace/workspace-settings";
import WorkspaceUsers from "@/components/workspace/workspace-users";
import { useFeatureFlags } from "@/contexts/feature-flags-context";
import { type SettingsSection } from "@/contexts/project-context";
import { type SubscriptionDetails, type UpcomingInvoiceInfo, type ActiveTrialInfo } from "@/lib/actions/checkout/types";
import { type WorkspaceStats } from "@/lib/actions/usage/types";
import { type ProjectApiKey } from "@/lib/api-keys/types";
import { permissionsForRole } from "@/lib/authorization/permissions";
import { Feature } from "@/lib/features/features";
import { type LicenseStatus } from "@/lib/license/types";
import {
  type WorkspaceInvitation,
  type WorkspaceRole,
  type WorkspaceWithOptionalUsers,
  WorkspaceTier,
} from "@/lib/workspaces/types";

import SettingsMenuItem, { type SettingsMenu } from "./settings-menu-item";

interface SharedSettingsProps {
  workspace: WorkspaceWithOptionalUsers;
  projectId: string;
  apiKeys: ProjectApiKey[];
  invitations: WorkspaceInvitation[];
  workspaceStats: WorkspaceStats | null;
  isOwner: boolean;
  currentUserRole: WorkspaceRole;
  subscription: SubscriptionDetails | null;
  upcomingInvoice: UpcomingInvoiceInfo | null;
  canManageBilling: boolean;
  trialEligible: boolean;
  trial: ActiveTrialInfo | null;
  slackClientId?: string;
  slackRedirectUri?: string;
  slackBrokerEnabled?: boolean;
  // Null where instance licensing doesn't apply (OSS app-server, Laminar Cloud).
  license: LicenseStatus | null;
  // Plan gate only; the role gate is `permissionsForRole(currentUserRole).viewAuditLog`.
  auditLogAvailable: boolean;
}

type Section = SettingsSection;

const VALID_SECTIONS = new Set<Section>([
  "usage",
  "team",
  "deployment",
  "integrations",
  "reports",
  "billing",
  "workspace-general",
  "llm-profiles",
  "license",
  "audit-log",
  "general",
  "project-api-keys",
  "model-costs",
  "render-templates",
  "security",
  "alerts",
]);

const SharedSettings = ({
  workspace,
  projectId,
  apiKeys,
  invitations,
  workspaceStats,
  isOwner,
  currentUserRole,
  subscription,
  upcomingInvoice,
  canManageBilling,
  trialEligible,
  trial,
  slackClientId,
  slackRedirectUri,
  slackBrokerEnabled,
  license,
  auditLogAvailable,
}: SharedSettingsProps) => {
  const searchParams = useSearchParams();
  const featureFlags = useFeatureFlags();
  const workspaceId = workspace.id;
  const canViewAuditLog = permissionsForRole(currentUserRole).viewAuditLog;
  const isFree = !!featureFlags[Feature.SUBSCRIPTION] && workspace.tierName === WorkspaceTier.FREE;

  // Billing / Data residency are feature-gated: hidden from the sidebar AND not renderable
  // via a direct ?tab= link when their flag is off.
  const isSectionEnabled = (section: Section): boolean => {
    if (section === "billing") return !!featureFlags[Feature.SUBSCRIPTION];
    if (section === "deployment") return !!featureFlags[Feature.DEPLOYMENT];
    if (section === "license") return !!license;
    if (section === "audit-log") return canViewAuditLog;
    if (section === "workspace-general") return isOwner;
    return true;
  };

  const rawSection = searchParams.get("tab") as Section | null;
  const activeSection: Section = (() => {
    if (!rawSection || !VALID_SECTIONS.has(rawSection)) return "general";
    // A real but disabled workspace section (feature flag off, or locked to the viewer's role)
    // lands on the default workspace section, not the project General panel the URL never named.
    if (!isSectionEnabled(rawSection)) return "usage";
    return rawSection;
  })();

  const sectionHref = (section: Section) => `/project/${projectId}/settings?tab=${section}`;

  const workspaceMenus = useMemo(() => {
    const items: SettingsMenu<Section>[] = [];
    items.push({ label: "General", section: "workspace-general", icon: Settings2, lock: isOwner ? null : "owner" });
    items.push({ label: "Usage", section: "usage", icon: Activity });
    items.push({ label: "Team", section: "team", icon: Users });
    if (featureFlags[Feature.DEPLOYMENT]) {
      items.push({ label: "Data residency", section: "deployment", icon: Cloud });
    }
    items.push({ label: "Integrations", section: "integrations", icon: Unplug });
    items.push({ label: "LLM profiles", section: "llm-profiles", icon: Sparkles });
    items.push({ label: "Signal reports", section: "reports", icon: FileBarChart });
    if (featureFlags[Feature.SUBSCRIPTION]) {
      items.push({ label: "Billing", section: "billing", icon: CreditCard });
    }
    if (license) {
      items.push({ label: "License", section: "license", icon: KeyRound });
    }
    items.push({ label: "Audit log", section: "audit-log", icon: ScrollText, lock: canViewAuditLog ? null : "admin" });
    return items;
  }, [featureFlags, isOwner, license, canViewAuditLog]);

  const projectMenus: SettingsMenu<Section>[] = [
    { label: "General", section: "general", icon: Settings2 },
    { label: "Project API Keys", section: "project-api-keys", icon: Key },
    { label: "Model costs", section: "model-costs", icon: DollarSign },
    { label: "Render templates", section: "render-templates", icon: Code2 },
    { label: "Security", section: "security", icon: ShieldCheck },
    { label: "Alerts", section: "alerts", icon: Bell },
  ];

  const renderSection = () => {
    switch (activeSection) {
      // Workspace sections
      case "usage":
        return <WorkspaceUsage workspaceStats={workspaceStats} workspace={workspace} isOwner={isOwner} trial={trial} />;
      case "team":
        return (
          <WorkspaceUsers
            invitations={invitations}
            workspace={workspace}
            isOwner={isOwner}
            currentUserRole={currentUserRole}
          />
        );
      case "deployment":
        return <WorkspaceDeployment workspace={workspace} />;
      case "integrations":
        if (isFree) {
          return (
            <>
              <SettingsSectionHeader title="Integrations" description="Manage your workspace integrations" />
              <UpgradeNotice
                title="Slack alerts aren't included in the Free plan"
                description="Upgrade to Pro to get Signal events and clusters in Slack."
                source="integrations"
              />
            </>
          );
        }
        return (
          <WorkspaceIntegrations
            workspaceId={workspace.id}
            slackClientId={slackClientId}
            slackRedirectUri={slackRedirectUri}
            slackBrokerEnabled={slackBrokerEnabled}
          />
        );
      case "reports":
        return (
          <WorkspaceReports
            workspaceId={workspace.id}
            slackClientId={slackClientId}
            slackRedirectUri={slackRedirectUri}
          />
        );
      case "billing":
        return (
          <WorkspaceBilling
            workspace={workspace}
            isOwner={isOwner}
            canManageBilling={canManageBilling}
            subscription={subscription}
            upcomingInvoice={upcomingInvoice}
            trialEligible={trialEligible}
          />
        );
      case "workspace-general":
        return <WorkspaceSettings workspace={workspace} isOwner={isOwner} />;
      case "llm-profiles":
        return <LlmProfiles workspaceId={workspaceId} />;
      case "license":
        return license && <WorkspaceLicense license={license} workspaceId={workspaceId} isOwner={isOwner} />;
      case "audit-log":
        return <AuditLog workspaceId={workspaceId} available={auditLogAvailable} />;
      // Project sections
      case "general":
        return (
          <>
            <SettingsSectionHeader title="General" description="Manage your project settings and preferences" />
            <div className="flex flex-col gap-8">
              <RenameProject />
              <DeleteProject />
            </div>
          </>
        );
      case "security":
        return (
          <>
            <SettingsSectionHeader title="Security" description="Control how this project handles sensitive data." />
            <div className="flex flex-col gap-8">
              <PiiRedaction currentUserRole={currentUserRole} />
            </div>
          </>
        );
      case "project-api-keys":
        return <ProjectApiKeys apiKeys={apiKeys} />;
      case "model-costs":
        return <CustomModelCosts />;
      case "render-templates":
        return <RenderTemplates />;
      case "alerts":
        if (isFree) {
          return (
            <>
              <SettingsSectionHeader title="Alerts" description="Get notified about new events or clusters." />
              <UpgradeNotice
                title="Alerts aren't included in the Free plan"
                description="Upgrade to Pro to get alerts on Signal events and clusters by Slack and email."
                source="alerts"
              />
            </>
          );
        }
        return (
          <AlertsSettings
            projectId={projectId}
            workspaceId={workspaceId}
            slackClientId={slackClientId}
            slackRedirectUri={slackRedirectUri}
          />
        );
      default:
        return null;
    }
  };

  const fillsHeight = activeSection === "audit-log" && auditLogAvailable;

  return (
    <div className="flex flex-col h-full gap-2">
      {/* Header is OUTSIDE the nested provider so its SidebarTrigger toggles the main project sidebar. */}
      <Header path="settings" />
      <SidebarProvider defaultOpen className="min-h-0 flex-1">
        <div className="flex flex-1 overflow-hidden">
          <Sidebar collapsible="none" className="w-72">
            <SidebarContent className="bg-background pl-2">
              <SidebarGroup className="pt-0">
                <SidebarSectionLabel>Project settings</SidebarSectionLabel>
                <SidebarMenu className="gap-0.5">
                  {projectMenus.map((m) => (
                    <SettingsMenuItem
                      key={m.section}
                      menu={m}
                      href={sectionHref(m.section)}
                      isActive={activeSection === m.section}
                    />
                  ))}
                </SidebarMenu>
              </SidebarGroup>

              <SidebarGroup className="pt-2">
                <SidebarSectionLabel>Workspace settings</SidebarSectionLabel>
                <SidebarMenu className="gap-0.5">
                  {workspaceMenus.map((m) => (
                    <SettingsMenuItem
                      key={m.section}
                      menu={m}
                      href={sectionHref(m.section)}
                      isActive={activeSection === m.section}
                    />
                  ))}
                </SidebarMenu>
              </SidebarGroup>

              <SidebarGroup className="pt-2">
                <SidebarSectionLabel>Appearance</SidebarSectionLabel>
                <div className="flex h-8 items-center justify-between px-2 text-sm">
                  <span>Theme</span>
                  <ThemeToggle />
                </div>
              </SidebarGroup>
            </SidebarContent>
          </Sidebar>
          {fillsHeight ? (
            // Fills the height so only its table scrolls, like the traces table.
            <div className="flex flex-1 flex-col gap-8 min-w-0 min-h-0 max-w-3xl 3xl:max-w-4xl mx-auto px-4 pb-4">
              {renderSection()}
            </div>
          ) : (
            <ScrollArea className="flex-1">
              <div className="flex flex-col gap-8 max-w-3xl 3xl:max-w-4xl mx-auto px-4 pb-32">{renderSection()}</div>
            </ScrollArea>
          )}
        </div>
      </SidebarProvider>
    </div>
  );
};

export default SharedSettings;

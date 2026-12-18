import { Lock, type LucideIcon } from "lucide-react";
import Link from "next/link";

import RoleLocked from "@/components/settings/role-lock";
import { type RoleLock } from "@/components/settings/role-lock/types";
import { Badge } from "@/components/ui/badge";
import { SidebarMenuButton, SidebarMenuItem } from "@/components/ui/sidebar";

export interface SettingsMenu<S extends string> {
  label: string;
  section: S;
  icon: LucideIcon;
  badge?: string;
  // Set when the viewer's role can't open the section: it shows muted, not as a link.
  lock?: RoleLock | null;
}

interface SettingsMenuItemProps<S extends string> {
  menu: SettingsMenu<S>;
  href: string;
  isActive: boolean;
}

const BUTTON_CLASS =
  "flex h-7 items-center flex-1 hover:overlay-hover active:overlay-selected data-[active=true]:overlay-selected";

export default function SettingsMenuItem<S extends string>({ menu, href, isActive }: SettingsMenuItemProps<S>) {
  const Icon = menu.icon;

  if (menu.lock) {
    return (
      <SidebarMenuItem className="h-7">
        <RoleLocked lock={menu.lock} side="right" className="flex w-full">
          <SidebarMenuButton aria-disabled className="flex h-7 items-center flex-1 opacity-50 pointer-events-none">
            <Icon />
            <span className="mr-2">{menu.label}</span>
            <Lock className="ml-auto size-3.5!" />
          </SidebarMenuButton>
        </RoleLocked>
      </SidebarMenuItem>
    );
  }

  return (
    <SidebarMenuItem className="h-7">
      <SidebarMenuButton asChild className={BUTTON_CLASS} isActive={isActive} tooltip={menu.label}>
        <Link href={href}>
          <Icon />
          <span className="mr-2">{menu.label}</span>
          {menu.badge && (
            <Badge
              variant="outline"
              className="h-5 px-1.5 text-[11px] font-normal border-primary/30 bg-primary/5 text-primary-text/80"
            >
              {menu.badge}
            </Badge>
          )}
        </Link>
      </SidebarMenuButton>
    </SidebarMenuItem>
  );
}

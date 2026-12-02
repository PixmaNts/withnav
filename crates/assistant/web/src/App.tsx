import { lazy, Suspense, useCallback, useEffect, useRef, useState } from "react";
import { MotionConfig } from "motion/react";
import { hasDevTools, useLiveUpdates } from "@/api/queries";
import { DevBar } from "@/components/DevBar";
import { InstantContext } from "@/components/motion";
import { PhoneHeader, Sidebar, TabBar } from "@/components/Shell";
import { Skeleton } from "@/components/ui/skeleton";
import { Toaster } from "@/components/ui/sonner";
import { TooltipProvider } from "@/components/ui/tooltip";
import { Drawer, DrawerContent, DrawerTitle } from "@/components/ui/drawer";
import { navScreen, useRoute, type Route, type Screen } from "@/lib/router";
import { useIsPhone } from "@/lib/useMedia";
import { useTheme } from "@/theme/ThemeProvider";
import { TodayScreen } from "@/screens/Today";
import { WorkScreen } from "@/screens/Work";
import { WorkDetail } from "@/screens/WorkDetail";
import { WorkflowsScreen } from "@/screens/Workflows";
import { TeamScreen } from "@/screens/Team";
import { AskScreen } from "@/screens/Ask";

// The Studio carries the graph library: loaded when a workflow opens.
const StudioScreen = lazy(() => import("@/screens/Studio"));

function ScreenFor({ route, screen }: { route: Route; screen: Screen }) {
  switch (screen) {
    case "today":
      return <TodayScreen />;
    case "work":
      return <WorkScreen tab={route.screen === "work" ? route.workTab : "open"} />;
    case "detail":
      return <WorkDetail key={route.id} id={route.id ?? ""} />;
    case "workflows":
      return <WorkflowsScreen />;
    case "studio":
      return (
        <Suspense fallback={<Skeleton className="h-40 w-full" />}>
          <StudioScreen key={route.id} id={route.id ?? ""} tab={route.studioTab} />
        </Suspense>
      );
    case "team":
      return <TeamScreen />;
    case "ask":
      return <AskScreen />;
  }
}

export function App() {
  useLiveUpdates();
  const phone = useIsPhone();
  const { mode } = useTheme();
  const { route, from, back } = useRoute();
  const main = useRef<HTMLElement>(null);

  // Switching datasets is chrome: everything swaps at once, nothing animates.
  const [instant, setInstant] = useState(false);
  const goInstant = useCallback(() => {
    setInstant(true);
    setTimeout(() => setInstant(false), 600);
  }, []);

  // A new screen starts at its top.
  const screenKey = `${route.screen}:${route.id ?? ""}`;
  useEffect(() => {
    if (!(phone && route.screen === "detail")) main.current?.scrollTo({ top: 0 });
  }, [screenKey, phone, route.screen]);

  // On a phone the work detail is a bottom sheet over the screen it came from.
  const sheet = phone && route.screen === "detail";
  const underneath: Screen = sheet ? navScreen(route, from) : route.screen;

  return (
    <MotionConfig reducedMotion="user">
      <InstantContext.Provider value={instant}>
        <TooltipProvider delay={300}>
          <div className="flex h-dvh flex-col overflow-hidden">
            {hasDevTools() && (import.meta.env.DEV || import.meta.env.VITE_DEVTOOLS === "1") && <DevBar onDatasetSwitch={goInstant} />}
            <div className={phone ? "flex min-h-0 flex-1 flex-col" : "grid min-h-0 flex-1 grid-cols-[212px_minmax(0,1fr)]"}>
              {phone ? <PhoneHeader /> : <Sidebar />}
              <main ref={main} className={phone ? "scrolly min-h-0 flex-1 overflow-auto px-3.5 pt-4 pb-7" : "scrolly min-h-0 min-w-0 overflow-auto px-7 pt-[22px] pb-12"}>
                <ScreenFor route={route} screen={underneath} />
              </main>
              {phone && <TabBar />}
            </div>
          </div>
          {phone && (
            <Drawer open={sheet} onOpenChange={(o) => !o && back()}>
              <DrawerContent className="bg-background" style={{ paddingBottom: "env(safe-area-inset-bottom)" }}>
                <DrawerTitle className="sr-only">Work item</DrawerTitle>
                <div className="scrolly min-h-0 flex-1 overflow-auto px-3.5 pt-3 pb-6">{route.screen === "detail" && route.id && <WorkDetail key={route.id} id={route.id} inSheet />}</div>
              </DrawerContent>
            </Drawer>
          )}
          <Toaster theme={mode} position={phone ? "bottom-center" : "bottom-center"} offset={phone ? 84 : 18} />
        </TooltipProvider>
      </InstantContext.Provider>
    </MotionConfig>
  );
}

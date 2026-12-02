import { Toaster as Sonner, type ToasterProps } from "sonner";
import { CheckCircleIcon, InfoIcon, WarningIcon, XCircleIcon, SpinnerIcon } from "@phosphor-icons/react";

// Sonner defaults to light: the theme is bound to the app's theme by the caller. Toasts narrate
// simulated outside events only; an answer is acknowledged in its own card, never in a toast.
const Toaster = ({ ...props }: ToasterProps) => (
  <Sonner
    className="toaster group"
    duration={4500}
    icons={{
      success: <CheckCircleIcon className="size-4" />,
      info: <InfoIcon className="size-4" />,
      warning: <WarningIcon className="size-4" />,
      error: <XCircleIcon className="size-4" />,
      loading: <SpinnerIcon className="size-4 animate-spin" />,
    }}
    style={
      {
        "--normal-bg": "var(--tx)",
        "--normal-text": "var(--bg)",
        "--normal-border": "transparent",
        "--border-radius": "8px",
        "--font-size": "13px",
      } as React.CSSProperties
    }
    {...props}
  />
);

export { Toaster };

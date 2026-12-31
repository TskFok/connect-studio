import type { Config } from "tailwindcss";
import tailwindcssAnimate from "tailwindcss-animate";

const config = {
  darkMode: ["selector", ':is([data-theme="dark"], .dark)'],
  content: [
    "./src/components/**/*.{ts,tsx}",
    "./src/workspaces/api/**/*.{ts,tsx}",
    "./src/workspaces/db/**/*.{ts,tsx}",
    "./src/workspaces/terminal/**/*.{ts,tsx}",
    "./src/workspaces/es/**/*.{ts,tsx}",
    "./src/workspaces/redis/**/*.{ts,tsx}",
  ],
  corePlugins: {
    preflight: false,
  },
  theme: {
    container: {
      center: true,
      padding: "2rem",
      screens: {
        "2xl": "1400px",
      },
    },
    extend: {
      colors: {
        border: "hsl(var(--term-border))",
        input: "hsl(var(--term-input))",
        ring: "hsl(var(--term-ring))",
        background: "hsl(var(--term-background))",
        foreground: "hsl(var(--term-foreground))",
        primary: {
          DEFAULT: "hsl(var(--term-primary))",
          foreground: "hsl(var(--term-primary-foreground))",
          hover: "var(--accent-hover)",
        },
        secondary: {
          DEFAULT: "hsl(var(--term-secondary))",
          foreground: "hsl(var(--term-secondary-foreground))",
        },
        destructive: {
          DEFAULT: "hsl(var(--term-destructive))",
          foreground: "hsl(var(--term-destructive-foreground))",
          hover: "var(--danger-hover)",
          soft: "var(--danger-soft)",
          border: "var(--danger-border)",
        },
        muted: {
          DEFAULT: "hsl(var(--term-muted))",
          foreground: "hsl(var(--term-muted-foreground))",
        },
        accent: {
          DEFAULT: "hsl(var(--term-accent))",
          foreground: "hsl(var(--term-accent-foreground))",
        },
        popover: {
          DEFAULT: "hsl(var(--term-popover))",
          foreground: "hsl(var(--term-popover-foreground))",
        },
        card: {
          DEFAULT: "hsl(var(--term-card))",
          foreground: "hsl(var(--term-card-foreground))",
        },
        sidebar: {
          DEFAULT: "hsl(var(--term-sidebar-background))",
          foreground: "hsl(var(--term-sidebar-foreground))",
          primary: "hsl(var(--term-sidebar-primary))",
          accent: "hsl(var(--term-sidebar-accent))",
          border: "hsl(var(--term-sidebar-border))",
        },
        surface: {
          DEFAULT: "var(--surface)",
          subtle: "var(--surface-2)",
          muted: "var(--surface-3)",
        },
        frame: "var(--bg-frame)",
        success: {
          DEFAULT: "var(--ok)",
          soft: "var(--ok-soft)",
          border: "var(--ok-border)",
        },
        warning: {
          DEFAULT: "var(--warn)",
          soft: "var(--warn-soft)",
          border: "var(--warn-border)",
        },
        info: {
          DEFAULT: "var(--info)",
          soft: "var(--info-soft)",
          border: "var(--info-border)",
        },
        overlay: "var(--overlay)",
        "inverse-foreground": "var(--text-inv)",
        "solid-foreground": "var(--solid-fg)",
      },
      backgroundImage: {
        "frame-gradient": "var(--bg-frame-gradient)",
      },
      borderRadius: {
        sm: "var(--cs-radius-sm)",
        md: "var(--cs-radius-md)",
        lg: "var(--cs-radius-lg)",
        xl: "var(--cs-radius-xl)",
        sheet: "var(--sheet-radius)",
        full: "var(--cs-radius-pill)",
      },
      fontFamily: {
        sans: ["var(--sans)"],
        mono: ["var(--mono)"],
      },
      boxShadow: {
        sm: "var(--shadow-sm)",
        md: "var(--shadow-md)",
        lg: "var(--shadow-lg)",
        panel: "var(--shadow-md)",
        sheet: "var(--sheet-shadow)",
      },
      keyframes: {
        "accordion-down": {
          from: { height: "0" },
          to: { height: "var(--radix-accordion-content-height)" },
        },
        "accordion-up": {
          from: { height: "var(--radix-accordion-content-height)" },
          to: { height: "0" },
        },
        "progress-indeterminate": {
          from: { transform: "translateX(-120%)" },
          to: { transform: "translateX(290%)" },
        },
      },
      animation: {
        "accordion-down": "accordion-down 0.2s ease-out",
        "accordion-up": "accordion-up 0.2s ease-out",
        "progress-indeterminate":
          "progress-indeterminate 1.4s ease-in-out infinite",
      },
    },
  },
  plugins: [tailwindcssAnimate],
} satisfies Config;

export default config;

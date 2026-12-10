import type { Config } from "tailwindcss";
import tailwindcssAnimate from "tailwindcss-animate";

const config = {
  darkMode: ["selector", '[data-theme="dark"]'],
  content: [
    "./src/workspaces/terminal/**/*.{ts,tsx}",
    "./src/workspaces/es/**/*.{ts,tsx}",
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
        },
        secondary: {
          DEFAULT: "hsl(var(--term-secondary))",
          foreground: "hsl(var(--term-secondary-foreground))",
        },
        destructive: {
          DEFAULT: "hsl(var(--term-destructive))",
          foreground: "hsl(var(--term-destructive-foreground))",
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
      },
      borderRadius: {
        lg: "var(--term-radius)",
        md: "calc(var(--term-radius) - 2px)",
        sm: "calc(var(--term-radius) - 4px)",
      },
      boxShadow: {
        panel: "0 8px 22px rgba(23, 51, 105, 0.08)",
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
      },
      animation: {
        "accordion-down": "accordion-down 0.2s ease-out",
        "accordion-up": "accordion-up 0.2s ease-out",
      },
    },
  },
  plugins: [tailwindcssAnimate],
} satisfies Config;

export default config;

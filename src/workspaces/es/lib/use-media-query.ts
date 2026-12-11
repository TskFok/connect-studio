import { useEffect, useState } from "react";

export const ES_DESKTOP_QUERY = "(min-width: 1024px)";

function getMediaQuery(query: string) {
  if (typeof window === "undefined" || typeof window.matchMedia !== "function") return null;
  return window.matchMedia(query);
}

export function useMediaQuery(query: string): boolean {
  const [matches, setMatches] = useState(() => getMediaQuery(query)?.matches === true);

  useEffect(() => {
    const media = getMediaQuery(query);
    const update = () => setMatches(media?.matches === true);
    update();

    if (typeof media?.addEventListener === "function" && typeof media.removeEventListener === "function") {
      media.addEventListener("change", update);
      return () => media.removeEventListener("change", update);
    }
    if (typeof media?.addListener === "function" && typeof media.removeListener === "function") {
      media.addListener(update);
      return () => media.removeListener(update);
    }
  }, [query]);

  return matches;
}

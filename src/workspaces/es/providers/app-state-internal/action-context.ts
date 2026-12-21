import type { SshProfile } from "../../types/connections";
import type { ConnectionSearchMetadata } from "../../types/requests";
import { AppStateShape } from "./types";
import type { Dispatch, MutableRefObject, SetStateAction } from "react";

/** 动作工厂所需的 Provider 内部状态与引用；在 value 的 useMemo 中按当前渲染构造。 */
export type AppStateActionContext = {
  state: AppStateShape;
  setState: Dispatch<SetStateAction<AppStateShape>>;
  setAiApiKeyConfigured: Dispatch<SetStateAction<boolean>>;
  aiKeyScope: MutableRefObject<string | null>;
  aiSettingsSaveQueue: MutableRefObject<Promise<void>>;
  indexFieldFetchInFlight: MutableRefObject<Map<string, Promise<string[] | null>>>;
  metadataFetchInFlight: MutableRefObject<Map<string, Promise<ConnectionSearchMetadata>>>;
  metadataGeneration: MutableRefObject<Map<string, number>>;
  committedState: MutableRefObject<AppStateShape>;
  mergedSshProfilesRef: MutableRefObject<SshProfile[]>;
};

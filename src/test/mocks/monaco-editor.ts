export const KeyMod = { CtrlCmd: 1 };
export const KeyCode = { Enter: 2 };

export const languages = {
  register: () => undefined,
  registerTokensProviderFactory: () => ({ dispose: () => undefined }),
  onLanguageEncountered: () => ({ dispose: () => undefined }),
  setLanguageConfiguration: () => ({ dispose: () => undefined }),
  registerCompletionItemProvider: () => ({ dispose: () => undefined }),
};

import { defaultStyles } from 'react-json-view-lite';
import 'react-json-view-lite/dist/index.css';

export const jsonSyntaxStyles = {
  ...defaultStyles,
  container: 'apix-json-container',
  label: 'apix-json-label',
  clickableLabel: 'apix-json-label apix-json-clickable',
  stringValue: 'apix-json-string',
  numberValue: 'apix-json-number',
  booleanValue: 'apix-json-boolean',
  nullValue: 'apix-json-null',
  undefinedValue: 'apix-json-undefined',
  otherValue: 'apix-json-other',
  punctuation: 'apix-json-punctuation',
  collapseIcon: 'apix-json-expander apix-json-collapse',
  expandIcon: 'apix-json-expander apix-json-expand',
  collapsedContent: 'apix-json-collapsed',
};

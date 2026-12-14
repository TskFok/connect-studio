import { parse as parseYaml } from 'yaml';
import type { BodyConfig, BodyFormField, KeyValueField, ProjectGlobalConfig } from '../types';
import {
  APIX_PROJECT_EXPORT_FORMAT,
  APIX_PROJECT_EXPORT_VERSION,
  ProjectImportError,
  type ApixExportedEndpoint,
  type ApixExportedModule,
  type ApixProjectExportFile,
} from './projectImportExport';
import { serializeProjectGlobalConfig } from './projectMerge';

type HttpVerb = 'get' | 'post' | 'put' | 'patch' | 'delete' | 'head' | 'options';

const HTTP_VERBS: HttpVerb[] = ['get', 'post', 'put', 'patch', 'delete', 'head', 'options'];

const EMPTY_BODY_CONFIG: BodyConfig = {
  bodyType: 'form-data',
  bodyFormFields: [{ key: '', value: '', description: '', enabled: true, type: 'text' }],
  body: '',
  rawType: 'json',
  binaryPath: '',
};

function isRecord(value: unknown): value is Record<string, unknown> {
  return !!value && typeof value === 'object' && !Array.isArray(value);
}

function parseDocument(text: string): Record<string, unknown> {
  let parsed: unknown;
  try {
    parsed = JSON.parse(text);
  } catch {
    try {
      parsed = parseYaml(text);
    } catch {
      throw new ProjectImportError('OpenAPI/Swagger 文件不是合法 JSON 或 YAML');
    }
  }
  if (!isRecord(parsed)) throw new ProjectImportError('OpenAPI/Swagger 根节点须为对象');
  return parsed;
}

function cleanBaseUrl(value: string): string {
  return value.replace(/\/+$/, '');
}

function readTitle(doc: Record<string, unknown>): string {
  const info = isRecord(doc.info) ? doc.info : {};
  const title = typeof info.title === 'string' && info.title.trim() ? info.title.trim() : 'OpenAPI 导入项目';
  return title;
}

function readBaseUrl(doc: Record<string, unknown>): string {
  if (Array.isArray(doc.servers) && isRecord(doc.servers[0]) && typeof doc.servers[0].url === 'string') {
    return cleanBaseUrl(doc.servers[0].url);
  }
  if (typeof doc.host === 'string' && doc.host.trim()) {
    const schemes = Array.isArray(doc.schemes) ? doc.schemes : [];
    const scheme = typeof schemes[0] === 'string' ? schemes[0] : 'https';
    const basePath = typeof doc.basePath === 'string' ? doc.basePath : '';
    return cleanBaseUrl(`${scheme}://${doc.host}${basePath}`);
  }
  return '';
}

function keyValue(key: string, description = ''): KeyValueField {
  return { key, value: '', description, enabled: true };
}

function parameterDescription(param: Record<string, unknown>): string {
  return typeof param.description === 'string' ? param.description : '';
}

type DocObject = Record<string, unknown>;

/** 仅跟随当前文档内的 JSON Pointer，不读取外部文件或 URL。 */
function resolve(doc: DocObject, input: unknown): DocObject | undefined {
  const visited = new Set<string>();
  let value = input;
  while (isRecord(value) && typeof value.$ref === 'string') {
    const ref = value.$ref;
    if (!ref.startsWith('#/') || visited.has(ref)) return;
    visited.add(ref);
    let pointer: string;
    try {
      pointer = decodeURIComponent(ref.slice(2));
    } catch {
      return;
    }
    value = doc;
    for (const part of pointer.split('/')) {
      const key = part.replace(/~1/g, '/').replace(/~0/g, '~');
      if (!value || typeof value !== 'object' || !Object.hasOwn(value, key)) return;
      value = (value as DocObject)[key];
    }
  }
  return isRecord(value) ? value : undefined;
}

function collectParams(doc: DocObject, pathItem: DocObject, operation: DocObject) {
  const allParams = [
    ...(Array.isArray(pathItem.parameters) ? pathItem.parameters : []),
    ...(Array.isArray(operation.parameters) ? operation.parameters : []),
  ].map(param => resolve(doc, param)).filter(isRecord);
  const headers = new Map<string, KeyValueField>();
  const queryParams = new Map<string, KeyValueField>();
  for (const param of allParams) {
    if (typeof param.name !== 'string' || !param.name.trim()) continue;
    const row = keyValue(param.name.trim(), parameterDescription(param));
    if (param.in === 'header') headers.set(row.key.toLowerCase(), row);
    if (param.in === 'query') queryParams.set(row.key, row);
  }

  const schemes = isRecord(doc.components) ? doc.components.securitySchemes : doc.securityDefinitions;
  const security = operation.security ?? doc.security;
  if (Array.isArray(security) && isRecord(schemes)) {
    // 数组内的方案互斥，同一个对象的要求必须同时满足。空对象允许匿名访问。
    for (const requirement of security.filter(isRecord)) {
      const fields = Object.keys(requirement).map(name => securityField(doc, schemes, name));
      if (!fields.every(field => field !== undefined)) continue;
      for (const field of fields) {
        const { key, value, query } = field;
        const target = query ? queryParams : headers;
        const id = query ? key : key.toLowerCase();
        target.set(id, { ...keyValue(key, target.get(id)?.description), value });
      }
      break;
    }
  }
  return { headers: [...headers.values()], queryParams: [...queryParams.values()], allParams };
}

function securityField(doc: DocObject, schemes: DocObject, name: string) {
  const auth = resolve(doc, schemes[name]);
  if (!auth) return;
  const scheme = auth.type === 'http' && typeof auth.scheme === 'string' ? auth.scheme.toLowerCase() : auth.type;
  if (scheme === 'bearer' || scheme === 'basic') {
    const value = scheme === 'bearer' ? 'Bearer {{token}}' : 'Basic {{basicAuth}}';
    return { key: 'Authorization', value, query: false };
  }
  if (scheme === 'apiKey' && typeof auth.name === 'string' && auth.name.trim() &&
      (auth.in === 'header' || auth.in === 'query')) {
    const variable = name.replace(/\W/g, '_').replace(/^(?=\d)/, '_') || 'apiKey';
    return { key: auth.name.trim(), value: `{{${variable}}}`, query: auth.in === 'query' };
  }
}

function pathWithVariables(path: string): string {
  return path.replace(/\{([^}]+)\}/g, (_, name: string) => `{{${name.trim()}}}`);
}

interface Sample {
  value: unknown;
  description?: string;
  file?: boolean;
  fields?: Map<string, Sample>;
}

function objectSample(fields: Map<string, Sample>): Sample {
  return { fields, value: Object.fromEntries([...fields].map(([key, field]) => [key, field.value])) };
}

function mergeField(fields: Map<string, Sample>, key: string, field: Sample) {
  const previous = fields.get(key);
  if (previous?.fields && field.fields) {
    for (const [name, child] of field.fields) mergeField(previous.fields, name, child);
    fields.set(key, { ...previous, ...field, ...objectSample(previous.fields) });
  } else {
    fields.set(key, field);
  }
}

function schemaExample(doc: DocObject, input: unknown): Sample | undefined {
  // 引用链之外还可能存在递归属性。仅跟踪当前路径，允许兄弟字段复用同一 schema。
  const visited = new Set<DocObject>();
  let remaining = 10_000;
  function visit(raw: unknown): Sample | undefined {
    if (--remaining < 0 || visited.size >= 64) return;
    const schema = resolve(doc, raw);
    if (!schema || visited.has(schema)) return;
    visited.add(schema);
    try {
      const sample = build(schema);
      if (!sample) return;
      if (schema.example !== undefined) sample.value = schema.example;
      else if (schema.default !== undefined) sample.value = schema.default;
      if (typeof schema.description === 'string') sample.description = schema.description;
      return sample;
    } finally {
      visited.delete(schema);
    }
  }

  function build(schema: DocObject): Sample | undefined {
    const fields = new Map<string, Sample>();
    let selected: Sample | undefined;
    for (const choices of [schema.oneOf, schema.anyOf]) {
      if (!Array.isArray(choices)) continue;
      for (const branch of choices) {
        selected = visit(branch);
        if (selected) break;
      }
      if (selected) break;
    }
    const merge = (part: Sample) => {
      if (isRecord(part.value)) {
        // 示例可能只提供部分属性，文件类型等信息仍以字段定义为准。
        const properties = new Map(part.fields);
        for (const [key, value] of Object.entries(part.value)) {
          properties.set(key, { ...properties.get(key), value });
        }
        for (const [key, field] of properties) mergeField(fields, key, field);
      } else {
        selected = part;
      }
    };
    if (selected) merge(selected);
    if (Array.isArray(schema.allOf)) {
      for (const branch of schema.allOf) {
        const part = visit(branch);
        if (part) merge(part);
      }
    }
    if (isRecord(schema.properties)) {
      for (const [key, property] of Object.entries(schema.properties)) {
        const field = visit(property);
        if (field) mergeField(fields, key, field);
      }
    }
    if (fields.size || schema.type === 'object' || isRecord(schema.properties)) {
      return objectSample(fields);
    }
    if (selected) return selected;
    if (schema.type === 'array' || schema.items) {
      const item = visit(schema.items);
      return { value: item ? [item.value] : [], file: item?.file };
    }
    if (schema.type === 'file' || schema.format === 'binary') return { value: '', file: true };
    if (schema.type === 'integer' || schema.type === 'number') return { value: 0 };
    if (schema.type === 'boolean') return { value: false };
    if (schema.type === 'string' || schema.example !== undefined || schema.default !== undefined) return { value: '' };
  }

  return visit(input);
}

const MULTIPART = 'multipart/form-data';
const URL_ENCODED = 'application/x-www-form-urlencoded';

function formBody(fields: Map<string, Sample>, multipart: boolean, example?: unknown): string {
  const bodyFormFields = Array.from(fields, ([key, field]): BodyFormField => {
    const row = keyValue(key, field.description);
    if (multipart && field.file) return { ...row, type: 'file', files: [] };
    const value = isRecord(example) && Object.hasOwn(example, key) ? example[key] : field.value;
    return { ...row, type: 'text', value: value && typeof value === 'object' ? JSON.stringify(value) : String(value ?? '') };
  });
  return JSON.stringify({
    ...EMPTY_BODY_CONFIG, bodyType: multipart ? 'form-data' : 'x-www-form-urlencoded', bodyFormFields,
  } satisfies BodyConfig);
}

function rawBody(example: unknown, rawType: BodyConfig['rawType'] = 'json'): string {
  return JSON.stringify({
    ...EMPTY_BODY_CONFIG, bodyType: 'raw', body: JSON.stringify(example, null, 2), rawType,
  } satisfies BodyConfig);
}

function bodyFromOperation(doc: DocObject, operation: DocObject, parameters: DocObject[]): string | null {
  const requestBody = resolve(doc, operation.requestBody);
  if (requestBody && isRecord(requestBody.content)) {
    const content = requestBody.content;
    const type = ['application/json', MULTIPART, URL_ENCODED, ...Object.keys(content)].find(key => isRecord(content[key]));
    if (!type) return null;
    const media = content[type] as DocObject;
    const sample = schemaExample(doc, media.schema);
    const example = media.example !== undefined ? media.example : sample?.value;
    if (type === MULTIPART || type === URL_ENCODED) {
      return formBody(sample?.fields ?? new Map(), type === MULTIPART, example);
    }
    return rawBody(example === undefined ? {} : example);
  }

  const consumes = Array.isArray(operation.consumes) ? operation.consumes : Array.isArray(doc.consumes) ? doc.consumes : [];
  const fields = new Map<string, Sample>();
  for (const param of parameters) {
    if (param.in !== 'formData' || typeof param.name !== 'string') continue;
    fields.set(param.name, schemaExample(doc, param) ?? { value: '' });
  }
  if (fields.size) {
    return formBody(fields, consumes.includes(MULTIPART) || [...fields.values()].some(field => field.file));
  }
  const body = [...parameters].reverse().find(param => param.in === 'body');
  if (!body) return null;
  const sample = schemaExample(doc, body.schema);
  return rawBody(sample ? sample.value : {}, consumes.includes('application/xml') ? 'xml' : 'json');
}

function endpointName(method: string, path: string, operation: Record<string, unknown>): string {
  for (const key of ['summary', 'operationId', 'description']) {
    const value = operation[key];
    if (typeof value === 'string' && value.trim()) return value.trim();
  }
  return `${method.toUpperCase()} ${path}`;
}

function moduleName(operation: Record<string, unknown>): string {
  if (Array.isArray(operation.tags) && typeof operation.tags[0] === 'string' && operation.tags[0].trim()) {
    return operation.tags[0].trim();
  }
  return '默认模块';
}

function buildGlobalConfig(baseUrl: string): string {
  const config: ProjectGlobalConfig = {
    headers: [],
    baseUrl,
    variables: [],
  };
  return serializeProjectGlobalConfig(config);
}

export function parseOpenApiToProjectExport(text: string): ApixProjectExportFile {
  const doc = parseDocument(text);
  if (typeof doc.openapi !== 'string' && typeof doc.swagger !== 'string') {
    throw new ProjectImportError('不是 OpenAPI 3.x 或 Swagger 2.0 文件');
  }
  const paths = isRecord(doc.paths) ? doc.paths : null;
  if (!paths) throw new ProjectImportError('缺少 paths');

  const modulesByName = new Map<string, ApixExportedModule>();
  const baseUrl = readBaseUrl(doc);
  let endpointSort = 0;

  for (const [path, pathItem] of Object.entries(paths)) {
    const pathValue = resolve(doc, pathItem);
    if (!isRecord(pathValue)) continue;
    for (const method of HTTP_VERBS) {
      const op = pathValue[method];
      if (!isRecord(op)) continue;
      const modName = moduleName(op);
      let mod = modulesByName.get(modName);
      if (!mod) {
        mod = { name: modName, sort_order: modulesByName.size, endpoints: [] };
        modulesByName.set(modName, mod);
      }
      const params = collectParams(doc, pathValue, op);
      const endpoint: ApixExportedEndpoint = {
        name: endpointName(method, path, op),
        protocol: 'http',
        method: method.toUpperCase(),
        url: pathWithVariables(path),
        headers: JSON.stringify(params.headers),
        params: JSON.stringify(params.queryParams),
        body: bodyFromOperation(doc, op, params.allParams),
        sort_order: endpointSort,
        response_status: null,
        response_time_ms: null,
        response_headers: null,
        response_body: null,
      };
      endpointSort += 1;
      mod.endpoints.push(endpoint);
    }
  }

  return {
    format: APIX_PROJECT_EXPORT_FORMAT,
    version: APIX_PROJECT_EXPORT_VERSION,
    exportedAt: Date.now(),
    project: {
      name: readTitle(doc),
      global_config: buildGlobalConfig(baseUrl),
    },
    modules: Array.from(modulesByName.values()),
  };
}

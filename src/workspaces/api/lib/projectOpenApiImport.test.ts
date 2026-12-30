import { describe, expect, it } from 'vitest';
import { APIX_PROJECT_EXPORT_FORMAT } from './projectImportExport';
import { parseOpenApiToProjectExport } from './projectOpenApiImport';
import { parseProjectGlobalConfig } from './projectMerge';

describe('parseOpenApiToProjectExport', () => {
  it('converts OpenAPI 3 JSON paths into tag modules and endpoints', () => {
    const payload = parseOpenApiToProjectExport(
      JSON.stringify({
        openapi: '3.0.3',
        info: { title: 'Pet API' },
        servers: [{ url: 'https://api.example.com' }],
        paths: {
          '/pets': {
            get: {
              tags: ['pet'],
              summary: 'List pets',
              parameters: [
                { name: 'tenant_id', in: 'header', schema: { type: 'string' } },
                { name: 'page', in: 'query', schema: { type: 'integer' } },
              ],
            },
            post: {
              tags: ['pet'],
              operationId: 'createPet',
              requestBody: {
                content: {
                  'application/json': {
                    schema: {
                      type: 'object',
                      properties: {
                        name: { type: 'string' },
                      },
                    },
                  },
                },
              },
            },
          },
          '/health': {
            get: {
              summary: 'Health',
            },
          },
        },
      })
    );

    expect(payload.format).toBe(APIX_PROJECT_EXPORT_FORMAT);
    expect(payload.project.name).toBe('Pet API');
    expect(parseProjectGlobalConfig(payload.project.global_config).baseUrl).toBe('https://api.example.com');
    expect(payload.modules.map((m) => m.name)).toEqual(['pet', '默认模块']);
    expect(payload.modules[0].endpoints[0]).toMatchObject({
      name: 'List pets',
      method: 'GET',
      url: '/pets',
    });
    expect(JSON.parse(payload.modules[0].endpoints[0].headers ?? '')).toEqual([
      { key: 'tenant_id', value: '', description: '', enabled: true },
    ]);
    expect(JSON.parse(payload.modules[0].endpoints[0].params ?? '[]')).toEqual([
      { key: 'page', value: '', description: '', enabled: true },
    ]);
    expect(JSON.parse(payload.modules[0].endpoints[1].body ?? '{}').bodyType).toBe('raw');
  });

  it('converts Swagger 2 JSON host and basePath into global baseUrl', () => {
    const payload = parseOpenApiToProjectExport(
      JSON.stringify({
        swagger: '2.0',
        info: { title: 'Legacy API' },
        schemes: ['https'],
        host: 'legacy.example.com',
        basePath: '/v2',
        paths: {
          '/users/{id}': {
            get: {
              tags: ['users'],
              operationId: 'getUser',
              parameters: [
                { name: 'id', in: 'path', type: 'string' },
                { name: 'X-Trace', in: 'header', type: 'string' },
              ],
            },
          },
        },
      })
    );

    expect(payload.project.name).toBe('Legacy API');
    expect(parseProjectGlobalConfig(payload.project.global_config).baseUrl).toBe('https://legacy.example.com/v2');
    expect(payload.modules[0].endpoints[0]).toMatchObject({
      name: 'getUser',
      url: '/users/{{id}}',
    });
  });

  it('parses OpenAPI YAML', () => {
    const payload = parseOpenApiToProjectExport(`
openapi: 3.0.0
info:
  title: YAML API
servers:
  - url: https://yaml.example.com
paths:
  /ping:
    get:
      tags:
        - system
      summary: Ping
`);

    expect(payload.project.name).toBe('YAML API');
    expect(payload.modules[0].name).toBe('system');
    expect(payload.modules[0].endpoints[0].url).toBe('/ping');
  });
});

function endpoints(doc: object) {
  return parseOpenApiToProjectExport(JSON.stringify(doc)).modules[0].endpoints;
}

describe('OpenAPI 引用、组合和认证', () => {
  it('解析带转义的局部指针、参数和请求体，分支内防循环且兄弟节点可复用', () => {
    const node = { $ref: '#/components/schemas/A~1B~0C' };
    const [post] = endpoints({
      openapi: '3.1.0',
      components: {
        parameters: {
          Page: { name: 'page', in: 'query', description: '页码' },
          Alias: { $ref: '#/components/parameters/Page' },
          Loop: { $ref: '#/components/parameters/Loop' },
        },
        requestBodies: { Create: { content: { 'application/json': { schema: {
          allOf: [
            { type: 'object', properties: { first: node, second: node } },
            { properties: { list: { type: 'array', items: node } } },
          ],
          properties: {
            flag: { oneOf: [{ $ref: '#/missing' }, { type: 'boolean' }, { type: 'integer' }] },
            count: { anyOf: [{ $ref: '#/components/schemas/Loop' }, { default: 0 }, { example: 8 }] },
          },
        } } } } },
        schemas: {
          'A/B~C': { properties: { id: { example: 7 }, next: node } },
          Loop: { $ref: '#/components/schemas/Other' },
          Other: { $ref: '#/components/schemas/Loop' },
        },
      },
      paths: { '/items': {
        parameters: [{ $ref: '#/components/parameters/Alias' }],
        post: {
          parameters: [{ $ref: '#/components/parameters/Loop' }, { $ref: 'https://example.test/unread' }],
          requestBody: { $ref: '#/components/requestBodies/Create' },
        },
      } },
    });
    expect(JSON.parse(post.params!)).toMatchObject([{ key: 'page', description: '页码' }]);
    expect(JSON.parse(JSON.parse(post.body!).body)).toEqual({
      first: { id: 7 }, second: { id: 7 }, list: [{ id: 7 }], flag: false, count: 0,
    });
  });

  it('继承第一组可用认证，操作级覆盖或禁用，同名请求头仅保留一个占位符', () => {
    const [get, post, put] = endpoints({
      openapi: '3.0.3',
      components: { securitySchemes: {
        jwt: { type: 'http', scheme: 'Bearer' },
        basic: { type: 'http', scheme: 'basic' },
        'api-key': { type: 'apiKey', name: 'X-API-Key', in: 'header', example: 'secret' },
        queryKey: { type: 'apiKey', name: 'access_key', in: 'query' },
      } },
      security: [{ missing: [] }, { jwt: [], 'api-key': [], queryKey: [] }, { basic: [] }],
      paths: { '/items': {
        get: { parameters: [{ name: 'x-api-key', in: 'header', example: 'secret' }] },
        post: { security: [{ basic: [] }] },
        put: { security: [] },
      } },
    });
    expect(JSON.parse(get.headers ?? '')).toHaveLength(2);
    expect(JSON.parse(get.headers ?? '')).toEqual(expect.arrayContaining([
      expect.objectContaining({ key: 'Authorization', value: 'Bearer {{token}}' }),
      expect.objectContaining({ key: 'X-API-Key', value: '{{api_key}}' }),
    ]));
    expect(JSON.parse(get.params!)).toMatchObject([{ key: 'access_key', value: '{{queryKey}}' }]);
    expect(JSON.parse(post.headers ?? '')).toMatchObject([{ key: 'Authorization', value: 'Basic {{basicAuth}}' }]);
    expect(JSON.parse(post.params!)).toEqual([]);
    expect(JSON.parse(put.headers ?? '')).toEqual([]);
    expect(JSON.stringify(get)).not.toContain('secret');
  });

  it('Swagger 2 支持全局参数、definitions 递归引用和 securityDefinitions', () => {
    const [post, put] = endpoints({
      swagger: '2.0',
      securityDefinitions: { auth: { type: 'basic' }, key: { type: 'apiKey', in: 'query', name: 'k' } },
      security: [{ auth: [] }],
      definitions: { User: { properties: { name: { default: 'Alice' }, parent: { $ref: '#/definitions/User' } } } },
      parameters: {
        trace: { name: 'X-Trace', in: 'header' },
        user: { name: 'user', in: 'body', schema: { $ref: '#/definitions/User' } },
      },
      paths: { '/user': {
        post: { parameters: [{ $ref: '#/parameters/trace' }, { $ref: '#/parameters/user' }] },
        put: { security: [{ key: [] }] },
      } },
    });
    expect(JSON.parse(post.headers ?? '')).toMatchObject([{ key: 'X-Trace' }, { key: 'Authorization', value: 'Basic {{basicAuth}}' }]);
    expect(JSON.parse(JSON.parse(post.body!).body)).toEqual({ name: 'Alice' });
    expect(JSON.parse(put.params!)).toMatchObject([{ key: 'k', value: '{{key}}' }]);
  });

  it('OpenAPI 3 multipart 从组合 schema 解析文本、文件与文件数组，URL 编码表单保留示例', () => {
    const file = { $ref: '#/components/schemas/File' };
    const [post, put] = endpoints({
      openapi: '3.0.3',
      components: { schemas: { File: { type: 'string', format: 'binary', example: '/private/local' } } },
      paths: { '/upload': {
        post: { requestBody: { content: { 'multipart/form-data': { schema: { allOf: [
          { properties: { note: { type: 'string', description: '备注', example: 'hello' } } },
          { properties: { photo: file, attachments: { type: 'array', items: file } } },
        ] } } } } },
        put: { requestBody: { content: { 'application/x-www-form-urlencoded': {
          schema: { properties: { count: { type: 'integer', default: 42 } } },
        } } } },
      } },
    });
    expect(JSON.parse(post.body!)).toMatchObject({ bodyType: 'form-data', bodyFormFields: [
      { key: 'note', type: 'text', description: '备注', value: 'hello' },
      { key: 'photo', type: 'file', value: '', files: [] },
      { key: 'attachments', type: 'file', value: '', files: [] },
    ] });
    expect(post.body).not.toContain('/private/local');
    expect(JSON.parse(put.body!)).toMatchObject({ bodyType: 'x-www-form-urlencoded', bodyFormFields: [
      { key: 'count', type: 'text', value: '42' },
    ] });
  });

  it('Swagger 2 表单继承 consumes 并使用操作级覆盖', () => {
    const [post, put] = endpoints({
      swagger: '2.0', consumes: ['multipart/form-data'],
      parameters: { upload: { in: 'formData', name: 'file', type: 'file' } },
      paths: { '/files': {
        post: { parameters: [{ $ref: '#/parameters/upload' }, { in: 'formData', name: 'title', type: 'string', default: 'test' }] },
        put: { consumes: ['application/x-www-form-urlencoded'], parameters: [{ in: 'formData', name: 'enabled', type: 'boolean', default: false }] },
      } },
    });
    expect(JSON.parse(post.body!)).toMatchObject({ bodyType: 'form-data', bodyFormFields: [
      { key: 'file', type: 'file', files: [] }, { key: 'title', type: 'text', value: 'test' },
    ] });
    expect(JSON.parse(put.body!)).toMatchObject({ bodyType: 'x-www-form-urlencoded', bodyFormFields: [
      { key: 'enabled', type: 'text', value: 'false' },
    ] });
  });
});

it('allOf 嵌套对象同名时保留各分支字段，表单的局部示例不丢失文件定义', () => {
  const [post, put] = endpoints({
    openapi: '3.1.0',
    paths: { '/nested': {
      post: { requestBody: { content: { 'application/json': { schema: { allOf: [
        { properties: { user: { properties: { name: { example: 'Lee' } } } } },
        { properties: { user: { properties: { active: { type: 'boolean' } } } } },
      ] } } } } },
      put: { requestBody: { content: { 'multipart/form-data': { schema: { allOf: [{
        properties: { title: { type: 'string' }, file: { type: 'string', format: 'binary' } },
        example: { title: '报告' },
      }] } } } } },
    } },
  });
  expect(JSON.parse(JSON.parse(post.body!).body)).toEqual({ user: { name: 'Lee', active: false } });
  expect(JSON.parse(put.body!).bodyFormFields).toMatchObject([
    { key: 'title', value: '报告' }, { key: 'file', type: 'file', files: [] },
  ]);
});

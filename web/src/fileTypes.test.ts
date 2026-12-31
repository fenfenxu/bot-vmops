import { describe, expect, it } from 'vitest'
import { canDropInto, defaultFilesRootId, filePath, parentPath, toApiFilePath } from './fileTypes'

describe('canDropInto', () => {
  it('允许移动到其他目录', () => {
    expect(canDropInto('a/file.txt', 'b')).toBe(true)
    expect(canDropInto('file.txt', 'a/b')).toBe(true)
    expect(canDropInto('a/b/c.txt', '')).toBe(true)
  })

  it('拒绝原地移动（目标即当前父目录）', () => {
    expect(canDropInto('a/file.txt', 'a')).toBe(false)
    expect(canDropInto('file.txt', '')).toBe(false)
  })

  it('拒绝拖到自身或自身内部', () => {
    expect(canDropInto('a', 'a')).toBe(false)
    expect(canDropInto('a', 'a/b')).toBe(false)
    expect(canDropInto('a/b', 'a/b/c/d')).toBe(false)
  })

  it('空前缀相似名不误判为子目录', () => {
    expect(canDropInto('log', 'logs')).toBe(true)
    expect(canDropInto('a', 'ab')).toBe(true)
    expect(canDropInto('log', 'log-archive')).toBe(true)
  })

  it('空 source 不允许', () => {
    expect(canDropInto('', 'a')).toBe(false)
  })
})

describe('filePath / parentPath', () => {
  it('拼接与回溯', () => {
    expect(filePath('', 'a')).toBe('a')
    expect(filePath('a/b', 'c')).toBe('a/b/c')
    expect(parentPath('a/b/c')).toBe('a/b')
    expect(parentPath('a')).toBe('')
  })
})

describe('toApiFilePath', () => {
  it('嵌套目录带上启动根 id，避免把第一段当成根', () => {
    const listed = 'review-packs'
    const child = filePath(listed, '1010-Matt-ClaudeCode实战全流程')
    expect(child).toBe('review-packs/1010-Matt-ClaudeCode实战全流程')
    expect(toApiFilePath('startup', child)).toBe('startup/review-packs/1010-Matt-ClaudeCode实战全流程')
    expect(toApiFilePath('startup', listed)).toBe('startup/review-packs')
    expect(toApiFilePath('startup', '')).toBe('startup/')
    expect(toApiFilePath('startup', '/')).toBe('startup/')
  })

  it('面包屑、上级和另一个根仍是 rootId/相对路径', () => {
    const crumbs = ['review-packs', '1010-Matt-ClaudeCode实战全流程']
    expect(toApiFilePath('startup', crumbs.join('/'))).toBe('startup/review-packs/1010-Matt-ClaudeCode实战全流程')
    expect(toApiFilePath('startup', crumbs.slice(0, -1).join('/'))).toBe('startup/review-packs')
    expect(toApiFilePath('other-root', filePath('logs', 'archive.txt'))).toBe('other-root/logs/archive.txt')
  })

  it('与根 id 同名的目录不会被收成根本身', () => {
    expect(toApiFilePath('startup', filePath('startup', 'child'))).toBe('startup/startup/child')
  })

  it('还不知道根 id 时保持相对路径', () => {
    expect(toApiFilePath('', 'review-packs/child')).toBe('review-packs/child')
  })
})

describe('defaultFilesRootId', () => {
  it('跳过非 files 根，并按路径顺序取第一个', () => {
    expect(defaultFilesRootId([
      { id: 'builtin-grok-agents', path: '/home/grok', purposes: ['grok-agents'] },
      { id: 'startup', path: '/workspace', purposes: ['files'] },
      { id: 'earlier', path: '/data', purposes: ['files'] },
    ])).toBe('earlier')
    expect(defaultFilesRootId([])).toBe('')
  })
})

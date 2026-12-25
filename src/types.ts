export interface Format {
  id: string
  extension: string
  name: string
}
export interface Startup {
  version: string
  language: 'zh' | 'en'
  qemu: string
  formats: Format[]
}
export interface ImageInfo {
  name: string
  path: string
  format: string
  bytes: string
  virtualBytes: string
  allocated: string | null
  backing: string | null
  details: string | null
  sha256: string
  md5: string
  layout: {
    sector: number
    scheme: string
    issues: string[]
    partitions: {
      number: number
      kind: string
      filesystem: string
      label: string
      start: string
      size: string
      bootable: boolean
    }[]
  }
}
export interface Result {
  files: string[]
  bytes: string
}

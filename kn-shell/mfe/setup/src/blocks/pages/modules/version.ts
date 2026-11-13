// The version an install runs, with what it declares (kn-dev spec p4/09 C12, C14, D4): one read of
// `module-versions/{id}` naming `manifest` and `package`, which are opt-in members. The package
// document is the version's own record of what it ships, read under the version's own admission;
// the tenant's edited rows are the Package tab's (`kn.module-resources`).
import { recordKeys, useApi } from '@kn/sdk/react';
import { useQuery } from '@tanstack/react-query';
import { MODULE_VERSIONS, MODULE_VERSIONS_PATH, REGISTRY_VERSIONS_PATH } from '../../../api.ts';
import { type ModuleVersion, packageFiles, readVersion } from './model.ts';

/** The members a contents read names: a sparse fieldset leaves out every other one. */
export const VERSION_FIELDS =
  'moduleId,version,name,author,tier,source,origin,baseUrl,manifestSha256,uiSha256,withdrawn,files,manifest,package';

export interface DeclaredVersion {
  readonly version: ModuleVersion;
  readonly files: ReadonlyMap<string, unknown>;
}

export function useDeclaredVersion(id: string | null, scope: 'tenant' | 'platform' = 'tenant') {
  const client = useApi();
  const base = scope === 'platform' ? REGISTRY_VERSIONS_PATH : MODULE_VERSIONS_PATH;
  return useQuery({
    queryKey: [...recordKeys.all(client.slug), MODULE_VERSIONS, 'declared', scope, id],
    enabled: id !== null && id !== '',
    // A stored version's manifest and package never change: the blocks of one page share one read.
    staleTime: 5 * 60_000,
    queryFn: async ({ signal }): Promise<DeclaredVersion> => {
      const answer = await client.get<{ data?: unknown }>(`${base}/${id}`, {
        signal,
        query: { 'fields[module-versions]': VERSION_FIELDS },
      });
      const version = readVersion(answer.data.data);
      if (version === null) {
        throw new Error('not a module version');
      }
      return { version, files: packageFiles(version.package) };
    },
  });
}

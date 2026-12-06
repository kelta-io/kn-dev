import { useWorkspace } from '@kn/shell-api';
import { useIssuer } from '@kn/shell-api/setup';
import { screen } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { renderWithShell } from '../testing/shell.tsx';

function Probe() {
  const issuer = useIssuer();
  const workspace = useWorkspace();
  return (
    <p data-testid="probe">
      {workspace.slug} {Object.keys(issuer).join(',')}
    </p>
  );
}

describe('shell api bridge', () => {
  it('gives a bundle the workspace and, of the issuer client, only explicit setup issuer commands', async () => {
    renderWithShell(<Probe />);
    expect(await screen.findByTestId('probe')).toHaveTextContent(
      'acme-co mintClaimLink,inviteUser,resetUserPassword,unlockUser,requestEmailVerification,listConnectedAppSecrets,mintConnectedAppSecret,deleteConnectedAppSecret,listConnectedAppGrants,revokeConnectedAppGrant,listMfaFactors,resetMfaFactor,listDeviceSessions,deleteDeviceSession,signOutEverywhere,reauthenticate',
    );
  });
});

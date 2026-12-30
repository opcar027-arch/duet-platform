package app.duet.calls;

import android.app.Activity;
import android.os.Build;
import androidx.annotation.NonNull;
import androidx.credentials.ClearCredentialStateRequest;
import androidx.credentials.Credential;
import androidx.credentials.CredentialManager;
import androidx.credentials.CredentialManagerCallback;
import androidx.credentials.CustomCredential;
import androidx.credentials.GetCredentialRequest;
import androidx.credentials.GetCredentialResponse;
import androidx.credentials.exceptions.ClearCredentialException;
import androidx.credentials.exceptions.GetCredentialCancellationException;
import androidx.credentials.exceptions.GetCredentialException;
import androidx.credentials.exceptions.NoCredentialException;
import com.google.android.libraries.identity.googleid.GetGoogleIdOption;
import com.google.android.libraries.identity.googleid.GoogleIdTokenCredential;
import com.google.android.libraries.identity.googleid.GoogleIdTokenParsingException;
import java.util.concurrent.Executor;

/**
 * Native Google Identity (Credential Manager + OIDC ID Token) integration for DUET 2.0.
 */
public final class GoogleAuthHelper {
    public interface Callback {
        void onResult(boolean ok, boolean cancelled, String idToken, String error);
    }

    private final Activity activity;
    private final CredentialManager credentialManager;

    public GoogleAuthHelper(Activity activity) {
        this.activity = activity;
        this.credentialManager = CredentialManager.create(activity);
    }

    private Executor mainExecutor() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
            return activity.getMainExecutor();
        }
        return command -> activity.runOnUiThread(command);
    }

    public void signIn(String serverClientId, String nonce, Callback cb) {
        if (serverClientId == null || serverClientId.trim().isEmpty()) {
            cb.onResult(false, false, null, "Missing Google Web Client ID configuration.");
            return;
        }
        GetGoogleIdOption googleIdOption = new GetGoogleIdOption.Builder()
            .setFilterByAuthorizedAccounts(false)
            .setServerClientId(serverClientId.trim())
            .setAutoSelectEnabled(false)
            .setNonce(nonce)
            .build();

        GetCredentialRequest request = new GetCredentialRequest.Builder()
            .addCredentialOption(googleIdOption)
            .build();

        credentialManager.getCredentialAsync(
            activity,
            request,
            null,
            mainExecutor(),
            new CredentialManagerCallback<GetCredentialResponse, GetCredentialException>() {
                @Override
                public void onResult(@NonNull GetCredentialResponse result) {
                    Credential credential = result.getCredential();
                    if (credential instanceof CustomCredential
                        && GoogleIdTokenCredential.TYPE_GOOGLE_ID_TOKEN_CREDENTIAL.equals(credential.getType())) {
                        try {
                            GoogleIdTokenCredential gCred = GoogleIdTokenCredential.createFrom(credential.getData());
                            cb.onResult(true, false, gCred.getIdToken(), null);
                        } catch (RuntimeException e) {
                            cb.onResult(false, false, null, "Invalid Google ID token format.");
                        }
                    } else {
                        cb.onResult(false, false, null, "Unexpected credential type returned by Google.");
                    }
                }

                @Override
                public void onError(@NonNull GetCredentialException e) {
                    if (e instanceof GetCredentialCancellationException) {
                        cb.onResult(false, true, null, "Google sign-in was cancelled.");
                    } else if (e instanceof NoCredentialException) {
                        cb.onResult(
                            false,
                            false,
                            null,
                            "No Google account credential available. Add a Google account on this device and verify OAuth package app.duet.calls.v2 + SHA-1."
                        );
                    } else {
                        String msg = e.getMessage();
                        cb.onResult(false, false, null, msg != null && !msg.isEmpty() ? msg : "Google sign-in failed.");
                    }
                }
            }
        );
    }

    public void signOut() {
        try {
            credentialManager.clearCredentialStateAsync(
                new ClearCredentialStateRequest(),
                null,
                mainExecutor(),
                new CredentialManagerCallback<Void, ClearCredentialException>() {
                    @Override
                    public void onResult(@NonNull Void result) {}

                    @Override
                    public void onError(@NonNull ClearCredentialException e) {}
                }
            );
        } catch (Throwable ignored) {}
    }
}

package app.duet.calls;

import android.content.Context;
import android.media.AudioDeviceInfo;
import android.media.AudioManager;
import android.os.Build;
import java.util.List;

/**
 * Hardware audio routing controller for DUET calls (Speakerphone, Earpiece, Wired, Bluetooth).
 */
public final class AudioRouteManager {
    private final AudioManager audioManager;

    public AudioRouteManager(Context ctx) {
        this.audioManager = (AudioManager) ctx.getSystemService(Context.AUDIO_SERVICE);
    }

    public void setCallMode(boolean active) {
        if (audioManager == null) return;
        try {
            audioManager.setMode(active ? AudioManager.MODE_IN_COMMUNICATION : AudioManager.MODE_NORMAL);
            if (!active) {
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                    audioManager.clearCommunicationDevice();
                } else {
                    audioManager.setSpeakerphoneOn(false);
                    audioManager.stopBluetoothSco();
                    audioManager.setBluetoothScoOn(false);
                }
            }
        } catch (Throwable ignored) {}
    }

    public void setRoute(String route) {
        if (audioManager == null || route == null) return;
        try {
            audioManager.setMode(AudioManager.MODE_IN_COMMUNICATION);
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                List<AudioDeviceInfo> devices = audioManager.getAvailableCommunicationDevices();
                AudioDeviceInfo target = null;
                for (AudioDeviceInfo d : devices) {
                    int t = d.getType();
                    if ("speaker".equals(route) && t == AudioDeviceInfo.TYPE_BUILTIN_SPEAKER) {
                        target = d;
                        break;
                    } else if ("earpiece".equals(route) && t == AudioDeviceInfo.TYPE_BUILTIN_EARPIECE) {
                        target = d;
                        break;
                    } else if ("bluetooth".equals(route) && (t == AudioDeviceInfo.TYPE_BLUETOOTH_SCO || t == AudioDeviceInfo.TYPE_BLE_HEADSET)) {
                        target = d;
                        break;
                    }
                }
                if (target != null) {
                    audioManager.setCommunicationDevice(target);
                }
            } else {
                if ("bluetooth".equals(route)) {
                    audioManager.setSpeakerphoneOn(false);
                    audioManager.startBluetoothSco();
                    audioManager.setBluetoothScoOn(true);
                } else if ("earpiece".equals(route)) {
                    audioManager.stopBluetoothSco();
                    audioManager.setBluetoothScoOn(false);
                    audioManager.setSpeakerphoneOn(false);
                } else {
                    audioManager.stopBluetoothSco();
                    audioManager.setBluetoothScoOn(false);
                    audioManager.setSpeakerphoneOn(true);
                }
            }
        } catch (Throwable ignored) {}
    }
}

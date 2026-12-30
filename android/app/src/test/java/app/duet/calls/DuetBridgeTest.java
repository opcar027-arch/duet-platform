package app.duet.calls;

import org.junit.Test;
import static org.junit.Assert.*;

public class DuetBridgeTest {
    @Test
    public void meetingIdNormalizationWorks() {
        assertEquals("482-910-3741", NativeBridge.normalizeMeetingIdFallback("482 910 3741"));
        assertEquals("482-910-3741", NativeBridge.normalizeMeetingIdFallback("4829103741"));
        assertEquals("123-456-789", NativeBridge.normalizeMeetingIdFallback("123-456-789"));
        assertEquals("", NativeBridge.normalizeMeetingIdFallback("abc1234567"));
        assertEquals("", NativeBridge.normalizeMeetingIdFallback("12345"));
    }
}

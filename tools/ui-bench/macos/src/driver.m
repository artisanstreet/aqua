#import <AppKit/AppKit.h>
#import <libproc.h>
#import <mach/mach_time.h>

uint64_t ticks_now(void) {
    return mach_absolute_time();
}

double tick_ns(void) {
    mach_timebase_info_data_t timebase;
    mach_timebase_info(&timebase);
    return (double)timebase.numer / timebase.denom;
}

double display_hz(void) {
    CGDisplayModeRef mode = CGDisplayCopyDisplayMode(CGMainDisplayID());
    double rate = CGDisplayModeGetRefreshRate(mode);
    CGDisplayModeRelease(mode);
    return rate;
}

bool find_window(int32_t pid, int width, int height) {
    @autoreleasepool {
        NSArray *windows = CFBridgingRelease(CGWindowListCopyWindowInfo(
            kCGWindowListOptionOnScreenOnly | kCGWindowListExcludeDesktopElements, kCGNullWindowID));
        for (NSDictionary *window in windows) {
            if ([window[(id)kCGWindowOwnerPID] intValue] != pid) continue;
            if ([window[(id)kCGWindowLayer] intValue] != 0) continue;
            CGRect frame;
            if (!CGRectMakeWithDictionaryRepresentation((__bridge CFDictionaryRef)window[(id)kCGWindowBounds], &frame)) continue;
            if (frame.size.width != width || frame.size.height < height) continue;
            return true;
        }
        return false;
    }
}

bool process_usage(int32_t pid, uint64_t *cpu, uint64_t *memory) {
    struct rusage_info_v4 usage;
    if (proc_pid_rusage(pid, RUSAGE_INFO_V4, (rusage_info_t *)&usage)) return false;
    *cpu = usage.ri_user_time + usage.ri_system_time;
    *memory = usage.ri_phys_footprint;
    return true;
}

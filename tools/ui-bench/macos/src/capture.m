#import <AppKit/AppKit.h>
#import <ScreenCaptureKit/ScreenCaptureKit.h>
#import <mach/mach_time.h>

typedef struct {
    size_t left, right, top, bottom;
    BOOL dark;
} TextRegion;

static TextRegion region(NSDictionary *bounds, BOOL dark) {
    size_t x = [bounds[@"x"] unsignedIntegerValue];
    size_t y = [bounds[@"y"] unsignedIntegerValue];
    size_t width = [bounds[@"width"] unsignedIntegerValue];
    size_t height = [bounds[@"height"] unsignedIntegerValue];
    size_t inset = dark ? 8 : 0;
    return (TextRegion){x + inset, x + width - inset, y + inset, y + height - inset, dark};
}

static BOOL hasInk(TextRegion label, const uint8_t *pixels, size_t stride) {
    size_t count = 0;
    for (size_t y = label.top; y < label.bottom; y++) {
        const uint8_t *row = pixels + y * stride;
        for (size_t x = label.left; x < label.right; x++) {
            uint8_t green = row[x * 4 + 1];
            if ((label.dark ? green < 95 : green > 120) && ++count >= 8) return YES;
        }
    }
    return NO;
}

@interface FrameCollector : NSObject<SCStreamOutput, SCStreamDelegate> {
    TextRegion labels[64];
    size_t labelCount;
}
@property(nonatomic, strong) SCStream *stream;
@property(nonatomic, strong) NSURL *directory;
@property(nonatomic, strong) dispatch_queue_t queue;
@property(nonatomic) FILE *file;
@property(nonatomic) BOOL record;
@property(nonatomic, strong) NSData *previous;
@property(nonatomic, strong) id monitor;
@property(nonatomic) size_t pressed, released, mismatched;
@property(nonatomic) size_t width, height, rows, columns, x, y, dx, dy;
@end

static void fail(NSString *message) {
    fprintf(stderr, "ScreenCaptureKit: %s\n", message.UTF8String);
    exit(2);
}

@implementation FrameCollector
- (void)save:(CVPixelBufferRef)image timestamp:(uint64_t)timestamp {
    size_t stride = CVPixelBufferGetBytesPerRow(image);
    size_t offset = CVPixelBufferGetHeight(image) - self.height;
    void *start = (uint8_t *)CVPixelBufferGetBaseAddress(image) + offset * stride;
    CGColorSpaceRef space = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
    CGContextRef context = CGBitmapContextCreate(start, self.width, self.height, 8, stride, space,
        kCGBitmapByteOrder32Little | kCGImageAlphaPremultipliedFirst);
    CGImageRef frame = CGBitmapContextCreateImage(context);
    NSString *name = [NSString stringWithFormat:@"%llu.png", timestamp];
    NSURL *path = [self.directory URLByAppendingPathComponent:name];
    CGImageDestinationRef output = CGImageDestinationCreateWithURL((__bridge CFURLRef)path, CFSTR("public.png"), 1, NULL);
    CGImageDestinationAddImage(output, frame, NULL);
    if (!CGImageDestinationFinalize(output)) fail(@"could not save frame");
    CFRelease(output);
    CGImageRelease(frame);
    CGContextRelease(context);
    CGColorSpaceRelease(space);
}

- (void)stream:(SCStream *)stream didStopWithError:(NSError *)error {
    fail(error.localizedDescription);
}

- (void)stream:(SCStream *)stream didOutputSampleBuffer:(CMSampleBufferRef)sample ofType:(SCStreamOutputType)type {
    @autoreleasepool {
        NSArray *attachments = (__bridge NSArray *)CMSampleBufferGetSampleAttachmentsArray(sample, false);
        NSDictionary *info = attachments.firstObject;
        NSInteger status = [info[SCStreamFrameInfoStatus] integerValue];
        if (status != SCFrameStatusComplete && status != SCFrameStatusStarted) return;
        uint64_t timestamp = [info[SCStreamFrameInfoDisplayTime] unsignedLongLongValue];
        CVPixelBufferRef image = CMSampleBufferGetImageBuffer(sample);
        if (!image || !timestamp) return;
        size_t height = CVPixelBufferGetHeight(image);
        if (height < _height || CVPixelBufferGetWidth(image) != _width) fail(@"unexpected window dimensions");
        if (CVPixelBufferLockBaseAddress(image, kCVPixelBufferLock_ReadOnly) != kCVReturnSuccess) fail(@"unreadable frame");
        size_t stride = CVPixelBufferGetBytesPerRow(image);
        const uint8_t *pixels = CVPixelBufferGetBaseAddress(image);
        uint32_t cells[_rows * _columns];
        for (size_t row = 0; row < _rows; row++) {
            size_t y = height - _height + _y + _dy * row;
            const uint32_t *line = (const uint32_t *)(pixels + y * stride);
            for (size_t col = 0; col < _columns; col++) {
                cells[row * _columns + col] = line[_x + _dx * col];
            }
        }
        uint64_t missing = 0;
        const uint8_t *content = pixels + (height - _height) * stride;
        for (size_t i = 0; i < labelCount; i++) {
            if (!hasInk(labels[i], content, stride)) missing |= UINT64_C(1) << i;
        }
        if (_record && !missing) {
            NSData *state = [NSData dataWithBytes:cells length:sizeof(cells)];
            if (![state isEqualToData:_previous]) [self save:image timestamp:timestamp];
            _previous = state;
        }
        CVPixelBufferUnlockBaseAddress(image, kCVPixelBufferLock_ReadOnly);
        uint64_t received = mach_absolute_time();
        fwrite(&timestamp, sizeof(timestamp), 1, _file);
        fwrite(&received, sizeof(received), 1, _file);
        fwrite(&missing, sizeof(missing), 1, _file);
        fwrite(cells, sizeof(cells), 1, _file);
        if (fflush(_file) || ferror(_file)) fail(@"writing frame samples");
    }
}

- (void)findWindow {
    [SCShareableContent getCurrentProcessShareableContentWithCompletionHandler:^(SCShareableContent *content, NSError *error) {
        if (error) fail(error.localizedDescription);
        for (SCWindow *window in content.windows) {
            if (!window.isOnScreen || window.frame.size.width != self.width || window.frame.size.height < self.height) continue;
            SCContentFilter *filter = [[SCContentFilter alloc] initWithDesktopIndependentWindow:window];
            SCStreamConfiguration *config = [SCStreamConfiguration new];
            config.width = self.width;
            config.height = window.frame.size.height;
            config.showsCursor = NO;
            config.ignoreShadowsSingleWindow = YES;
            config.queueDepth = 6;
            config.minimumFrameInterval = CMTimeMake(1, 240);
            config.colorSpaceName = kCGColorSpaceSRGB;
            config.pixelFormat = kCVPixelFormatType_32BGRA;
            self.stream = [[SCStream alloc] initWithFilter:filter configuration:config delegate:self];
            NSError *registrationError = nil;
            if (![self.stream addStreamOutput:self type:SCStreamOutputTypeScreen sampleHandlerQueue:self.queue error:&registrationError]) fail(registrationError.localizedDescription);
            [self.stream startCaptureWithCompletionHandler:^(NSError *startError) {
                if (startError) fail(startError.localizedDescription);
            }];
            return;
        }
        dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 5 * NSEC_PER_MSEC), self.queue, ^{
            [self findWindow];
        });
    }];
}

- (void)listen:(NSPoint)point {
    _monitor = [NSEvent addLocalMonitorForEventsMatchingMask:NSEventMaskLeftMouseDown | NSEventMaskLeftMouseUp handler:^NSEvent *(NSEvent *event) {
        if (!NSEqualPoints(event.locationInWindow, point)) return event;
        if (event.type == NSEventTypeLeftMouseDown) {
            if (self.pressed != self.released) self.mismatched++;
            self.pressed++;
        } else {
            self.released++;
            if (self.pressed != self.released) self.mismatched++;
        }
        return event;
    }];
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INTERACTIVE, 0), ^{
        char action;
        NSInteger serial = 0;
        while (read(STDIN_FILENO, &action, 1) == 1) {
            NSEventType type;
            switch (action) {
                case 's': {
                    dispatch_async(dispatch_get_main_queue(), ^{
                        NSDictionary *result = @{@"presses": @(self.pressed), @"releases": @(self.released), @"reordered": @(self.mismatched)};
                        NSData *data = [NSJSONSerialization dataWithJSONObject:result options:0 error:nil];
                        if (![data writeToURL:[self.directory URLByAppendingPathComponent:@"events.json"] atomically:YES]) fail(@"saving event delivery");
                    });
                    continue;
                }
                case 'v': [self findWindow]; continue;
                case 'm': type = NSEventTypeMouseMoved; break;
                case 'd': type = NSEventTypeLeftMouseDown; serial++; break;
                case 'u': type = NSEventTypeLeftMouseUp; break;
                default: fail(@"unknown mouse event"); return;
            }
            dispatch_async(dispatch_get_main_queue(), ^{
                for (NSWindow *window in NSApp.windows) {
                    if (!window.isVisible || window.frame.size.width != self.width || window.frame.size.height < self.height) continue;
                    NSEvent *event = [NSEvent mouseEventWithType:type location:point modifierFlags:0
                        timestamp:NSProcessInfo.processInfo.systemUptime windowNumber:window.windowNumber
                        context:nil eventNumber:serial clickCount:type == NSEventTypeMouseMoved ? 0 : 1
                        pressure:type == NSEventTypeLeftMouseDown ? 1.0 : 0.0];
                    [NSApp postEvent:event atStart:NO];
                    return;
                }
                fail(@"no benchmark window for input");
            });
        }
    });
}

- (void)start {
    NSDictionary *env = NSProcessInfo.processInfo.environment;
    NSData *data = [NSData dataWithContentsOfFile:env[@"UI_BENCH_LAYOUT"]];
    NSDictionary *layout = data ? [NSJSONSerialization JSONObjectWithData:data options:0 error:nil] : nil;
    if (!layout) fail(@"missing layout");
    _width = [layout[@"width"] unsignedIntegerValue];
    _height = [layout[@"height"] unsignedIntegerValue];
    NSDictionary *button = layout[@"button"];
    NSArray *text = layout[@"text"];
    if (!text.count || text.count >= 64) fail(@"invalid label count");
    for (NSDictionary *field in text) labels[labelCount++] = region(field[@"bounds"], NO);
    labels[labelCount++] = region(button, YES);
    for (size_t i = 0; i < labelCount; i++) {
        TextRegion label = labels[i];
        if (label.left >= label.right || label.top >= label.bottom || label.right > _width || label.bottom > _height) {
            fail(@"invalid label bounds");
        }
    }
    CGFloat x = [button[@"x"] doubleValue] + [button[@"width"] doubleValue] / 2;
    CGFloat y = [button[@"y"] doubleValue] + [button[@"height"] doubleValue] / 2;
    _directory = [NSURL fileURLWithPath:env[@"UI_BENCH_CAPTURE"] isDirectory:YES];
    _record = [env[@"UI_BENCH_RECORD"] boolValue];
    _rows = [layout[@"rows"] unsignedIntegerValue];
    _columns = [layout[@"columns"] unsignedIntegerValue];
    _dx = [layout[@"step_x"] unsignedIntegerValue];
    _dy = [layout[@"step_y"] unsignedIntegerValue];
    NSDictionary *cell = layout[@"cell"];
    _x = [cell[@"x"] unsignedIntegerValue] + [cell[@"width"] unsignedIntegerValue] / 2;
    _y = [cell[@"y"] unsignedIntegerValue] + [cell[@"height"] unsignedIntegerValue] / 2;
    if (!_rows || !_columns || _rows > _height || _columns > _width ||
        _x + (_columns - 1) * _dx >= _width || _y + (_rows - 1) * _dy >= _height) fail(@"invalid grid");
    _file = fopen([_directory URLByAppendingPathComponent:@"frames.bin"].fileSystemRepresentation, "wb");
    if (!_file) fail(@"opening frames.bin");
    _queue = dispatch_queue_create("ui.bench.capture", DISPATCH_QUEUE_SERIAL);
    [self listen:NSMakePoint(x, _height - y)];
    if (![env[@"UI_BENCH_DEFER"] boolValue]) [self findWindow];
}
@end

__attribute__((constructor))
static void start_observer(void) {
    if (!getenv("UI_BENCH_CAPTURE")) return;
    dispatch_async(dispatch_get_main_queue(), ^{
        static FrameCollector *collector;
        collector = [FrameCollector new];
        [collector start];
    });
}

void *napi_register_module_v1(void *environment, void *exports) {
    return exports;
}

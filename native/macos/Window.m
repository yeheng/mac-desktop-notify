#import "Windows.h"

BOOL confirm(NSString *title, NSString *text, NSString *action, NSView *input) {
    NSAlert *alert = [NSAlert new];
    alert.messageText = title;
    alert.informativeText = text ?: @"";
    [alert addButtonWithTitle:action];
    [alert addButtonWithTitle:@"取消"];
    if (input)
        alert.accessoryView = input;
    [NSApp activateIgnoringOtherApps:YES];
    return [alert runModal] == NSAlertFirstButtonReturn;
}
BOOL confirmSafe(NSString *title, NSString *text, NSString *action, NSView *input) {
    NSAlert *alert = [NSAlert new];
    alert.messageText = title;
    alert.informativeText = text ?: @"";
    [alert addButtonWithTitle:@"取消"];
    [alert addButtonWithTitle:action];
    if (input)
        alert.accessoryView = input;
    [NSApp activateIgnoringOtherApps:YES];
    return [alert runModal] == NSAlertSecondButtonReturn;
}

@implementation MDNWindow
- (NSWindow *)window:(NSString *)title width:(CGFloat)w height:(CGFloat)h {
    NSWindow *window =
        [[NSWindow alloc] initWithContentRect:NSMakeRect(0, 0, w, h)
                                    styleMask:NSWindowStyleMaskTitled | NSWindowStyleMaskClosable |
                                              NSWindowStyleMaskResizable | NSWindowStyleMaskMiniaturizable
                                      backing:NSBackingStoreBuffered
                                        defer:NO];
    window.title = title;
    window.releasedWhenClosed = NO;
    window.delegate = self;
    window.contentMinSize = NSMakeSize(MIN(w, 740), MIN(h, 380));
    [window center];
    return window;
}
- (void)show:(NSWindow *)window {
    [NSApp activateIgnoringOtherApps:YES];
    [window makeKeyAndOrderFront:nil];
}
- (NSButton *)button:(NSString *)title action:(SEL)action {
    return [NSButton buttonWithTitle:title target:self action:action];
}
- (void)place:(NSView *)v in:(NSWindow *)w frame:(NSRect)r mask:(NSAutoresizingMaskOptions)mask {
    v.frame = r;
    v.autoresizingMask = mask;
    [w.contentView addSubview:v];
}
- (NSPopUpButton *)popup:(NSArray *)options {
    NSPopUpButton *menu = [NSPopUpButton new];
    [menu addItemsWithTitles:options];
    return menu;
}
@end

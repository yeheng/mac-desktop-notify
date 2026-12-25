#import <AppKit/AppKit.h>

// Objective-C comparisons and logical operators yield int. Boxing them directly emits JSON 0/1.
static inline NSNumber *jsonBool(BOOL flag) { return flag ? @YES : @NO; }
static inline id value(id x) { return x == NSNull.null ? nil : x; }
static inline NSString *actionTitle(NSDictionary *action) {
    NSString *label = action[@"label"];
    if (([action[@"options"] count] || [action[@"comment"] boolValue] || [action[@"confirm"] boolValue]) &&
        ![label hasSuffix:@"…"])
        return [label stringByAppendingString:@"…"];
    return label;
}
BOOL confirm(NSString *title, NSString *text, NSString *action, NSView *input);
BOOL confirmSafe(NSString *title, NSString *text, NSString *action, NSView *input);
NSColor *mdn_color(id value);

@protocol MDNWindowHost <NSObject>
@property(readonly) NSDictionary *settings, *profile;
@property(readonly) NSArray *live;
- (void)send:(NSDictionary *)event;
- (void)pause;
- (void)showSettings;
- (void)mute:(NSDictionary *)item;
- (void)retry:(NSDictionary *)item;
- (void)invoke:(NSDictionary *)item action:(NSDictionary *)action;
- (void)previewRadius:(NSInteger)radius;
@end

@interface MDNWindow : NSObject <NSWindowDelegate>
@property(weak) id<MDNWindowHost> host;
@property(strong) NSWindow *window;
- (NSWindow *)window:(NSString *)title width:(CGFloat)w height:(CGFloat)h;
- (void)show:(NSWindow *)window;
- (NSButton *)button:(NSString *)title action:(SEL)action;
- (NSPopUpButton *)popup:(NSArray *)options;
- (void)place:(NSView *)v in:(NSWindow *)w frame:(NSRect)r mask:(NSAutoresizingMaskOptions)mask;
@end

@interface MDNHistoryWindow : MDNWindow <NSTableViewDataSource, NSTableViewDelegate, NSSearchFieldDelegate>
@property(copy) NSString *selection;
@property(readonly) BOOL stackOnly;
- (void)showHistory:(NSInteger)filter;
- (void)updateHistory:(NSArray *)items undo:(BOOL)undo;
- (void)reload;
- (NSEvent *)handleKey:(NSEvent *)event;
@end

@interface MDNSettingsWindow : MDNWindow <NSTableViewDataSource, NSTableViewDelegate, NSSearchFieldDelegate>
- (void)showSettings;
- (void)loadSettings;
- (void)saveFailed;
- (void)retrySaveStarted;
- (NSArray *)metricKeys;
- (NSEvent *)handleKey:(NSEvent *)event;
@end

import sys

PATHS = [
    "/Applications/Cricut Design Space 9.81.app/Contents/Resources/app.asar/design-space-app/main.js",
    "/Users/macbook/cricut_deploy/work981/app/design-space-app/main.js",
]

# (old, new) exact-match replacements. Each must be unique in the file.
REPL = [
    # _initMetaData: trace the two init steps
    (
        '_initMetaData(){return m(this,null,function*(){yield this._initProjectInfo(),yield this._matCheckoutService.initShoppingQuote()',
        '_initMetaData(){return m(this,null,function*(){console.log("DBG initMetaData: start"),yield this._initProjectInfo(),console.log("DBG initMetaData: projectInfo done"),yield this._matCheckoutService.initShoppingQuote(),console.log("DBG initMetaData: quote done")',
    ),
    # initShoppingQuote: trace entry + canvas graphics + metrics
    (
        "initShoppingQuote(){return m(this,null,function*(){if(!this._networkQuery.online){",
        'initShoppingQuote(){return m(this,null,function*(){console.log("DBG quote: start");if(!this._networkQuery.online){',
    ),
    (
        "this.canvasGraphics=yield this._criCanvasOperationsService.getCanvasGraphics({includeUserOwnedImages:!1,ignoreHiddenLayersAndGuides:!0,includeFonts:!0}),this.analyticsMetrics=yield this._criCanvasOperationsService.getAnalyticsMetrics();",
        'this.canvasGraphics=yield this._criCanvasOperationsService.getCanvasGraphics({includeUserOwnedImages:!1,ignoreHiddenLayersAndGuides:!0,includeFonts:!0}),console.log("DBG quote: graphics done"),this.analyticsMetrics=yield this._criCanvasOperationsService.getAnalyticsMetrics(),console.log("DBG quote: metrics done");',
    ),
    (
        "let x=yield this._getCreditCards(),e={quoteItems:",
        'let x=yield this._getCreditCards(),console.log("DBG quote: creditcards done"),e={quoteItems:',
    ),
    (
        "if(e.quoteItems.length||e.quoteFeatures.length){let t=yield this._criCompositionAdapter.getShoppingQuote?.(e);t&&this._handleQuoteResult([t,e.quoteFeatures])}else this._matPreviewUIManager.setEntitlementStatus(!0)",
        'if(console.log("DBG quote: items=",e.quoteItems.length,"features=",e.quoteFeatures.length,"hasQuoteFn=",typeof this._criCompositionAdapter.getShoppingQuote),e.quoteItems.length||e.quoteFeatures.length){let t=yield this._criCompositionAdapter.getShoppingQuote?.(e);console.log("DBG quote: quoteResult=",!!t),t&&this._handleQuoteResult([t,e.quoteFeatures])}else this._matPreviewUIManager.setEntitlementStatus(!0)',
    ),
    # loadMats: trace start / mat selection / composition / error
    (
        "loadMats(){return m(this,null,function*(){if(this._matPreviewUiQuery.isReturningFromSlg()){",
        'loadMats(){return m(this,null,function*(){console.log("DBG loadMats: start");if(this._matPreviewUiQuery.isReturningFromSlg()){',
    ),
    (
        "let e=yield this._determineMatSelection();if(e){",
        'let e=yield this._determineMatSelection(),console.log("DBG loadMats: matSelection=",!!e);if(e){',
    ),
    (
        'catch(e){this._logger.error("Failed to load mats",e)',
        'catch(e){console.log("DBG loadMats: FAILED",e&&e.message),this._logger.error("Failed to load mats",e)',
    ),
    # _determineMatSelection entry
    (
        "_determineMatSelection(){return m(this,null,function*(){",
        '_determineMatSelection(){return m(this,null,function*(){console.log("DBG detMatSel: start");',
    ),
]

for path in PATHS:
    try:
        m = open(path).read()
    except OSError as ex:
        print(path, "SKIP", ex)
        continue
    n0 = len(m)
    ok = 0
    for old, new in REPL:
        c = m.count(old)
        if c == 1:
            m = m.replace(old, new)
            ok += 1
        else:
            print("  !! count", c, "for:", old[:60])
    open(path, "w").write(m)
    print(path, "applied", ok, "/", len(REPL), n0, "->", len(m))
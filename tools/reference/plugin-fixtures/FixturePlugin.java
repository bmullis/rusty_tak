package org.rustytak.rt28d;

import gov.tak.api.plugin.IPlugin;
import gov.tak.api.plugin.IServiceController;

/** Synthetic qualification fixture: no UI, network, storage, or map effects. */
public final class FixturePlugin implements IPlugin {
    public FixturePlugin(IServiceController services) {}
    @Override public void onStart() {}
    @Override public void onStop() {}
}

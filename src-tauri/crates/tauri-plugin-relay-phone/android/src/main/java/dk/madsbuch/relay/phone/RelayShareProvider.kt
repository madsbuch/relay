package dk.madsbuch.relay.phone

import androidx.core.content.FileProvider

/**
 * Serves files Relay shares (a Signal link code). Its own class, because the app's generated
 * manifest already registers androidx's FileProvider, and one component can't have two entries.
 */
class RelayShareProvider : FileProvider()

import { BrowserRouter, Route, Routes } from 'react-router-dom'
import { Layout } from './components/Layout'
import { VideoGrid } from './components/VideoGrid'
import { SourcePage } from './pages/SourcePage'
import { SettingsPage } from './pages/SettingsPage'
import { DownloadsPage } from './pages/DownloadsPage'
import { NewSourcePage, SourcesPage } from './pages/SourcesPage'
import { AppProvider } from './state'

function AllVideos() {
  return (
    <div className="flex flex-col gap-4">
      <h1 className="text-xl font-semibold">Videos</h1>
      <VideoGrid />
    </div>
  )
}

export default function App() {
  return (
    <BrowserRouter>
      <AppProvider>
        <Layout>
          <Routes>
            <Route path="/" element={<AllVideos />} />
            <Route path="/sources" element={<SourcesPage />} />
            <Route path="/sources/new" element={<NewSourcePage />} />
            <Route path="/sources/:id/*" element={<SourcePage />} />
            <Route path="/downloads" element={<DownloadsPage />} />
            <Route path="/settings" element={<SettingsPage />} />
            <Route path="*" element={<p className="text-sm text-zinc-500">Not found.</p>} />
          </Routes>
        </Layout>
      </AppProvider>
    </BrowserRouter>
  )
}
